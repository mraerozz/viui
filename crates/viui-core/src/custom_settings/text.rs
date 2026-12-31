//! The host supplies printable Unicode through its typed queue. Controls come
//! exclusively from physical key edges, even when both APIs report them.
use super::*;
use crate::host::input::{
    MOD_SHIFT, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TextRequest {
    Search,
    Numeric(usize),
    Close,
}

#[derive(Default)]
struct Buffer {
    value: String,
    cursor: usize,
    replace: bool,
}

impl Buffer {
    fn insert(&mut self, c: char) {
        if self.replace {
            *self = Self::default();
        }
        self.value.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    fn key(&mut self, vk: u8) {
        if self.replace && matches!(vk, VK_DELETE | VK_BACK) {
            *self = Self::default();
            return;
        }
        let prev = self.value[..self.cursor].char_indices().next_back().map_or(0, |(i, _)| i);
        let next = self.cursor + self.value[self.cursor..].chars().next().map_or(0, char::len_utf8);
        match vk {
            VK_BACK => {
                self.value.drain(prev..self.cursor);
                self.cursor = prev;
            }
            VK_DELETE => {
                self.value.drain(self.cursor..next);
            }
            VK_LEFT => self.cursor = prev,
            VK_RIGHT => self.cursor = next,
            VK_HOME => self.cursor = 0,
            VK_END => self.cursor = self.value.len(),
            _ => return,
        }
        self.replace = false;
    }

    fn display(&self) -> String {
        if self.replace {
            return format!("[{}]", self.value);
        }
        let mut label = self.value.clone();
        label.insert(self.cursor, '|');
        label
    }
}

struct Numeric {
    id: RowId,
    ptr: usize,
    original: SettingValueKind,
    buffer: Buffer,
    invalid: bool,
}

#[derive(Default)]
pub(super) struct TextState {
    search: Option<Buffer>,
    edit: Option<Numeric>,
    pub keys: MenuKeys,
    pub changed: bool,
}

impl TextState {
    pub fn active(&self) -> bool {
        self.search.is_some() || self.edit.is_some()
    }
    pub fn numeric(&self) -> bool {
        self.edit.is_some()
    }
    pub fn query(&self) -> &str {
        self.search.as_ref().map_or("", |s| &s.value)
    }
    pub fn field(&self) -> String {
        match &self.search {
            Some(b) if self.numeric() => b.value.clone(),
            Some(b) => b.display(),
            None => "Search settings".into(),
        }
    }
    pub fn readout(&self, ptr: usize) -> Option<String> {
        self.edit.as_ref().filter(|e| e.ptr == ptr).map(|e| e.buffer.display())
    }
    pub fn invalid(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| e.invalid)
    }

    pub fn begin(&mut self, request: TextRequest, snap: &SettingsSnapshot) -> bool {
        match request {
            TextRequest::Search if !self.numeric() => {
                self.search.get_or_insert_with(Buffer::default);
            }
            TextRequest::Numeric(ptr) => {
                let Some(row) = snap.items().find(|r| r.ptr == ptr) else {
                    return false;
                };
                let Some(value) = numeric_value(row, snap.is_pengvin) else {
                    return false;
                };
                self.edit = Some(Numeric {
                    id: snap.id(row),
                    ptr,
                    original: row.kind.clone(),
                    buffer: Buffer { cursor: value.len(), value, replace: true },
                    invalid: false,
                });
            }
            TextRequest::Search => {}
            TextRequest::Close => {
                *self = Self::default();
            }
        }
        self.keys = MenuKeys::default();
        self.active()
    }

    pub fn valid(&self, snap: &SettingsSnapshot) -> bool {
        self.edit.as_ref().is_none_or(|edit| {
            snap.items().any(|r| r.ptr == edit.ptr && snap.id(r) == edit.id && editable(r) && r.kind == edit.original)
        })
    }

    pub fn typed(&mut self, chars: &str) {
        for c in chars.chars().filter(|c| !c.is_control()) {
            if let Some(edit) = &mut self.edit {
                if c.is_ascii_digit()
                    || c == '-'
                    || (matches!(c, '.' | ',') && matches!(edit.original, SettingValueKind::Float { .. }))
                {
                    edit.buffer.insert(if c == ',' { '.' } else { c });
                    edit.invalid = false;
                }
            } else if let Some(search) = &mut self.search {
                search.insert(c);
                self.changed = true;
            }
        }
    }

    pub fn key(&mut self, snap: &SettingsSnapshot, vk: u8, modifiers: u8, edge: bool) -> Option<SettingsMutation> {
        if !edge {
            return None;
        }
        if vk == VK_ESCAPE {
            if self.edit.take().is_none() {
                self.search = None;
                self.changed = true;
            }
            self.keys = MenuKeys::default();
            return None;
        }
        if let Some(edit) = &mut self.edit {
            if vk == VK_RETURN {
                let mutation = snap
                    .items()
                    .find(|r| r.ptr == edit.ptr && snap.id(r) == edit.id && r.kind == edit.original)
                    .and_then(|item| parse(item, &edit.buffer.value, snap.is_pengvin));
                if mutation.is_none() {
                    edit.invalid = true;
                    return None;
                }
                self.edit = None;
                return mutation;
            }
            if vk == VK_TAB {
                self.edit = None;
                self.traverse(modifiers);
            } else {
                edit.buffer.key(vk);
            }
        } else if let Some(search) = &mut self.search {
            match vk {
                VK_TAB => self.traverse(modifiers),
                VK_UP => self.keys.up = true,
                VK_DOWN => self.keys.down = true,
                VK_RETURN => self.keys.enter = true,
                _ => {
                    search.key(vk);
                    self.changed |= matches!(vk, VK_BACK | VK_DELETE);
                }
            }
        }
        None
    }

    pub fn traverse(&mut self, modifiers: u8) {
        if modifiers & MOD_SHIFT != 0 {
            self.keys.up = true;
        } else {
            self.keys.down = true;
        }
    }
}

pub(super) fn numeric_value(item: &SettingItemInfo, pengvin: bool) -> Option<String> {
    if !editable(item) {
        return None;
    }
    use SettingValueKind::*;
    match item.kind {
        Float { val, min, max, step }
            if val.is_finite() && min < max && step > 0. && step.is_finite() && min.is_finite() && max.is_finite() =>
        {
            Some(val.to_string())
        }
        IntSlider { val, min, max, step } if min < max && step > 0 => Some(val.to_string()),
        // Host choice rows and unresolved converters must remain steppers. Wide
        // observers are integer domains, never native i32 converter inputs.
        Int { val, min, max, step }
            if min < max
                && step > 0
                && !pengvin
                && item.format_hash == 0
                && item.alt_format_hash == 0
                && item.options.is_empty()
                && (item.is_64bit || item.is_u8 || item.template_hash == TPL_INT_A)
                && (item.live_value.is_empty() || item.live_value.trim().parse::<i128>() == Ok(val)) =>
        {
            Some(val.to_string())
        }
        _ => None,
    }
}

fn parse(item: &SettingItemInfo, input: &str, pengvin: bool) -> Option<SettingsMutation> {
    numeric_value(item, pengvin)?;
    use SettingValueKind::*;
    match item.kind {
        Float { .. } => snap_float(item, input.trim().parse().ok()?),
        Int { .. } | IntSlider { .. } => snap_int(item, input.trim().parse().ok()?),
        _ => None,
    }
}

pub(super) fn snap_float(item: &SettingItemInfo, requested: f64) -> Option<SettingsMutation> {
    let SettingValueKind::Float { min, max, step, .. } = item.kind else {
        return None;
    };
    if !requested.is_finite() || !(min.is_finite() && max.is_finite() && step.is_finite()) || min >= max || step <= 0. {
        return None;
    }
    let (lo, hi, step) = (f64::from(min), f64::from(max), f64::from(step));
    let value =
        if requested >= hi { hi } else { (lo + ((requested.max(lo) - lo) / step).round() * step).clamp(lo, hi) };
    Value::Float(value as f32).mutation(item)
}

pub(super) fn snap_int(item: &SettingItemInfo, requested: i128) -> Option<SettingsMutation> {
    let (SettingValueKind::Int { min, max, step, .. } | SettingValueKind::IntSlider { min, max, step, .. }) = item.kind
    else {
        return None;
    };
    if min >= max || step <= 0 {
        return None;
    }
    let v = requested.clamp(min, max);
    let aligned = if v == max { max } else { min + (v - min + step / 2) / step * step };
    Value::Int(aligned.min(max)).mutation(item)
}

#[derive(Default)]
pub(super) struct Repeat {
    target: Option<(usize, bool, Instant)>,
}

impl Repeat {
    pub fn sample(&mut self, ptr: usize, keys: &mut MenuKeys, held: (bool, bool), now: Instant) {
        if keys.left || keys.right {
            self.target = Some((ptr, keys.left, now + Duration::from_millis(300)));
        } else if let Some((owner, left, due)) = self.target {
            if owner != ptr || held != (left, !left) || keys.enter || keys.up || keys.down {
                self.target = None;
            } else if now >= due {
                keys.left = left;
                keys.right = !left;
                self.target = Some((ptr, left, now + Duration::from_millis(65)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom_pengvin::test_action;

    fn slider() -> SettingsSnapshot {
        let mut row = test_action(0);
        row.ptr = 44;
        row.kind = SettingValueKind::IntSlider { val: 7, min: 2, max: 32, step: 5 };
        SettingsSnapshot {
            sections: vec![SettingsSectionInfo { title: String::new(), items: vec![row] }],
            ..Default::default()
        }
    }

    #[test]
    fn search_types_hotkeys_and_processes_controls_only_on_fresh_edges() {
        let snap = slider();
        let mut text = TextState::default();
        assert!(text.begin(TextRequest::Search, &snap));
        for key in b"QEZXCF" {
            text.typed(&char::from(*key).to_ascii_lowercase().to_string());
            assert_eq!(text.key(&snap, *key, 0, true), None);
        }
        text.typed("é\u{8}\t\r");
        assert_eq!(text.query(), "qezxcfé");
        assert!(!text.keys.enter && !text.keys.tab_next && !text.keys.tab_prev && !text.keys.down);
        text.key(&snap, VK_BACK, 0, true);
        text.key(&snap, VK_BACK, 0, false);
        assert_eq!(text.query(), "qezxcf");
        text.key(&snap, VK_LEFT, 0, true);
        text.typed("ø");
        assert_eq!(text.query(), "qezxcøf");
        for (vk, modifiers) in [(VK_TAB, 0), (VK_TAB, MOD_SHIFT), (VK_RETURN, 0)] {
            text.key(&snap, vk, modifiers, true);
            let edge = std::mem::take(&mut text.keys);
            assert_eq!(
                (edge.up, edge.down, edge.enter),
                (modifiers != 0, vk == VK_TAB && modifiers == 0, vk == VK_RETURN)
            );
            text.key(&snap, vk, modifiers, false);
            assert!(!text.keys.up && !text.keys.down && !text.keys.enter);
        }
    }

    #[test]
    fn escape_cancels_only_one_layer_then_yields_native_back() {
        let snap = slider();
        let mut text = TextState::default();
        text.begin(TextRequest::Search, &snap);
        text.typed("audio");
        assert!(text.begin(TextRequest::Numeric(44), &snap));
        text.typed("29");
        assert_eq!(text.key(&snap, VK_ESCAPE, 0, true), None);
        assert!(!text.numeric() && text.active());
        text.key(&snap, VK_ESCAPE, 0, false);
        assert_eq!(text.query(), "audio");
        text.key(&snap, VK_ESCAPE, 0, true);
        assert!(!text.active());
        assert_eq!(text.query(), "");
        assert_eq!(Value::read(&snap.sections[0].items[0]), Some(Value::Int(7)));
    }

    #[test]
    fn numeric_commit_is_single_edge_anchored_at_min_and_rejects_stale_rows() {
        let mut snap = slider();
        let mut text = TextState::default();
        text.begin(TextRequest::Numeric(44), &snap);
        text.typed("qezxcf-\r");
        assert!(text.key(&snap, VK_RETURN, 0, true).is_none());
        assert!(text.invalid());
        text.key(&snap, VK_BACK, 0, true);
        text.typed("19\r");
        assert!(text.key(&snap, VK_RETURN, 0, false).is_none());
        assert_eq!(text.key(&snap, VK_RETURN, 0, true), Some(SettingsMutation::SetInt { ptr: 44, value: 17 }));
        assert!(!text.active());
        snap.sections[0].items[0].is_u8 = true;
        text.begin(TextRequest::Numeric(44), &snap);
        text.typed("100");
        assert_eq!(text.key(&snap, VK_RETURN, 0, true), Some(SettingsMutation::SetU8 { ptr: 44, value: 32 }));
        text.begin(TextRequest::Numeric(44), &snap);
        snap.sections[0].items[0].native.title = 55;
        assert!(!text.valid(&snap));
        assert!(text.key(&snap, VK_RETURN, 0, true).is_none());
    }

    #[test]
    fn decimal_edit_drag_and_arrow_share_the_float_step() {
        let mut snap = slider();
        snap.sections[0].items[0].kind = SettingValueKind::Float { val: 0.25, min: -0.5, max: 1., step: 0.25 };
        let row = &snap.sections[0].items[0];
        let mut state = TextState::default();
        state.begin(TextRequest::Numeric(44), &snap);
        state.typed("0,49");
        let commit = state.key(&snap, VK_RETURN, 0, true);
        assert_eq!(commit, Some(SettingsMutation::SetFloat { ptr: 44, value: 0.5 }));
        assert_eq!(commit, snap_float(row, 0.49));
        assert_eq!(commit, step_item(row, MenuKeys { right: true, ..Default::default() }, false));
        for invalid in ["NaN", "inf", "", "2.3.4"] {
            assert!(parse(row, invalid, false).is_none());
        }
    }

    #[test]
    fn exact_signed_and_unsigned_payloads_survive_edit_snapshot_and_revert() {
        for (min, max, unsigned) in
            [(i128::from(i64::MIN), i128::from(i64::MAX), false), (0, i128::from(u64::MAX), true)]
        {
            for target in [min, max, max - 1, (1i128 << 53) + 1] {
                let mut snap = slider();
                let row = &mut snap.sections[0].items[0];
                row.is_64bit = true;
                row.native.unsigned = unsigned;
                row.kind = SettingValueKind::Int { val: target, min, max, step: 1 };
                let expected = parse(row, &target.to_string(), false).unwrap();
                let SettingsMutation::SetInt64 { value, .. } = expected else { panic!() };
                assert_eq!(decode_wide(value.to_le_bytes(), unsigned), target);
                let mut session = Session::default();
                session.observe(&snap, 1);
                let id = snap.id(&snap.sections[0].items[0]);
                snap.optimistic_apply(SettingsMutation::SetInt64 { ptr: 44, value: 5 });
                session.observe(&snap, 1);
                assert_eq!(session.revert(&snap, id), Some(expected));
                snap.optimistic_apply(expected);
                assert_eq!(Value::read(&snap.sections[0].items[0]), Some(Value::Int(target)));
                assert_eq!(value_text(&snap.sections[0].items[0]), target.to_string());
            }
        }
    }

    #[test]
    fn repeat_stays_with_one_control_and_stops_on_release() {
        let now = Instant::now();
        let mut repeat = Repeat::default();
        let mut first = MenuKeys { left: true, ..Default::default() };
        repeat.sample(5, &mut first, (true, false), now);
        for (ms, ptr, held, expected) in [
            (299, 5, true, false),
            (300, 5, true, true),
            (364, 5, true, false),
            (365, 5, true, true),
            (430, 6, true, false),
            (500, 5, true, false),
            (600, 5, false, false),
        ] {
            let mut keys = MenuKeys::default();
            repeat.sample(ptr, &mut keys, (held, false), now + Duration::from_millis(ms));
            assert_eq!(keys.left, expected);
        }
    }
}
