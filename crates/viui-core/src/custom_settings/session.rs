//! Pointer-free state which may survive a tab rebuild. Only the current snapshot
//! supplies actionable rows, including when returning from another category.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct RowId {
    pub tab: u32,
    group: u32,
    section: u32,
    title: u32,
    template: u32,
    format: u32,
    alt: u32,
    action: u32,
    width: (bool, bool, bool),
}

impl SettingsSnapshot {
    pub(super) fn tab_id(&self) -> u32 {
        self.tabs.iter().find(|t| t.index == self.active_tab).map_or(0, |t| t.id)
    }

    pub(super) fn items(&self) -> impl Iterator<Item = &SettingItemInfo> + Clone {
        self.sections.iter().flat_map(|sec| &sec.items)
    }

    pub(super) fn id(&self, item: &SettingItemInfo) -> RowId {
        // Detail views share a tab and generic section names. The Back row's
        // section is the host's per-mod heading.
        let group = if self.is_pengvin {
            self.sections
                .first()
                .and_then(|sec| sec.items.first())
                .filter(|row| row.action_hash == crate::custom_pengvin::MODS_BACK)
                .map_or(0, |row| row.native.section)
        } else {
            0
        };
        RowId {
            tab: self.tab_id(),
            group,
            section: item.native.section,
            title: item.native.title,
            template: item.template_hash,
            format: item.format_hash,
            alt: item.alt_format_hash,
            action: item.action_hash,
            width: (item.is_u8, item.is_64bit, item.native.unsigned),
        }
    }

    pub(super) fn unique(&self, id: RowId) -> Option<&SettingItemInfo> {
        let mut matches = self.items().filter(|item| self.id(item) == id);
        let item = matches.next()?;
        matches.next().is_none().then_some(item)
    }

    pub(crate) fn restore_focused(&self, intended: Option<usize>) -> Option<SettingsMutation> {
        let item = self.items().find(|i| i.native.reset_focused)?;
        (intended.is_none_or(|ptr| ptr == item.ptr) && editable(item) && Value::read(item).is_some())
            .then_some(SettingsMutation::RestoreFocused { vm_ptr: self.vm_ptr, ptr: item.ptr })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Value {
    Bool(bool),
    Float(f32),
    Int(i128),
    Enum(i32),
}

impl Value {
    pub fn read(item: &SettingItemInfo) -> Option<Self> {
        use SettingValueKind::*;
        match item.kind {
            Bool(v) => Some(Self::Bool(v)),
            Float { val, min, max, step } if val.is_finite() && min <= max && step > 0. => Some(Self::Float(val)),
            Int { val, .. } | IntSlider { val, .. } => Some(Self::Int(val)),
            HashEnum { idx, .. } => Some(Self::Enum(idx)),
            _ => None,
        }
    }

    pub fn mutation(self, item: &SettingItemInfo) -> Option<SettingsMutation> {
        if !editable(item) {
            return None;
        }
        use SettingValueKind::*;
        use SettingsMutation::*;
        let ptr = item.ptr;
        Some(match (self, &item.kind) {
            (Self::Bool(value), Bool(_)) => SetBool { ptr, value },
            (Self::Float(value), Float { min, max, .. }) if value.is_finite() && (*min..=*max).contains(&value) => {
                SetFloat { ptr, value }
            }
            (Self::Int(v), Int { min, max, .. } | IntSlider { min, max, .. }) if (*min..=*max).contains(&v) => {
                if item.is_u8 {
                    SetU8 { ptr, value: v.try_into().ok()? }
                } else if item.is_64bit {
                    let value = if item.native.unsigned {
                        i64::from_le_bytes(u64::try_from(v).ok()?.to_le_bytes())
                    } else {
                        v.try_into().ok()?
                    };
                    SetInt64 { ptr, value }
                } else {
                    SetInt { ptr, value: v.try_into().ok()? }
                }
            }
            (Self::Enum(idx), HashEnum { max, .. }) if (0..=*max).contains(&idx) => SetHashEnumIndex { ptr, idx },
            _ => return None,
        })
    }

    fn matches(self, item: &SettingItemInfo) -> bool {
        if let (Self::Float(a), SettingValueKind::Float { val, step, .. }) = (self, &item.kind) {
            return (a - val).abs() <= step * 0.0001;
        }
        Self::read(item) == Some(self)
    }
}

struct Baseline {
    original: Value,
    label: String,
    dirty: bool,
}

struct Indexed {
    id: RowId,
    title: String,
    terms: String,
    unique: bool,
}

#[derive(Default)]
pub(super) struct Session {
    owner: Option<(u64, usize, bool)>,
    index: HashMap<u32, Vec<Indexed>>,
    original: HashMap<RowId, Baseline>,
    reverting: VecDeque<RowId>,
    awaiting: Option<RowId>,
    expected_tab: Option<u32>,
    interrupted: bool,
    destination: Option<RowId>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum RevertStep {
    Tab(usize),
    Write(SettingsMutation),
}

impl Session {
    pub fn changed_owner(&self, snap: &SettingsSnapshot, page: u64) -> bool {
        self.owner.is_some_and(|o| o != (page, snap.vm_ptr, snap.is_pengvin))
    }
    pub fn observe(&mut self, snap: &SettingsSnapshot, page: u64) {
        let owner = Some((page, snap.vm_ptr, snap.is_pengvin));
        if self.owner != owner {
            *self = Self { owner, ..Self::default() };
        }
        let mut seen = HashSet::new();
        let duplicates: HashSet<_> = snap.items().map(|r| snap.id(r)).filter(|&id| !seen.insert(id)).collect();
        let mut index = Vec::new();
        for sec in &snap.sections {
            for item in &sec.items {
                let id = snap.id(item);
                let unique = !duplicates.contains(&id);
                let mut terms = format!(
                    "{} {} {} {} {} {}",
                    sec.title,
                    item.title,
                    item.desc,
                    value_text(item),
                    item.live_value,
                    item.display_value
                );
                for option in &item.options {
                    terms.push(' ');
                    terms.push_str(option);
                }
                index.push(Indexed { id, title: item.title.clone(), terms: terms.to_lowercase(), unique });
                if !unique {
                    self.original.remove(&id);
                    continue;
                }
                if snap.is_pengvin && item.native.title == crate::custom_pengvin::GRAPHICS_PRESET {
                    continue; // This is a confirmed, multi-row operation.
                }
                if let Some(value) = Value::read(item) {
                    let base = self.original.entry(id).or_insert_with(|| Baseline {
                        original: value,
                        label: value_text(item).into_owned(),
                        dirty: false,
                    });
                    base.dirty = !base.original.matches(item);
                    if !base.dirty && !item.live_value.is_empty() {
                        base.label = value_text(item).into_owned();
                    }
                }
            }
        }
        self.index.insert(snap.tab_id(), index);
        if self.expected_tab.is_some_and(|tab| tab != snap.tab_id()) {
            self.stop();
        }
        if let Some(id) = self.awaiting.take()
            && self.dirty(id)
        {
            // A rejected or clamped write must never drive an automatic retry loop.
            self.stop();
        }
    }

    pub fn coverage(&self) -> usize {
        self.index.len()
    }
    pub fn baseline(&self, id: RowId) -> Option<&str> {
        self.original.get(&id).map(|b| b.label.as_str())
    }
    pub fn dirty(&self, id: RowId) -> bool {
        self.original.get(&id).is_some_and(|b| b.dirty)
    }
    pub fn count(&self) -> usize {
        self.original.values().filter(|b| b.dirty).count()
    }
    pub fn revert(&self, snap: &SettingsSnapshot, id: RowId) -> Option<SettingsMutation> {
        let base = self.original.get(&id)?;
        if !base.dirty {
            return None;
        }
        base.original.mutation(snap.unique(id)?)
    }
    pub fn start(&mut self, snap: &SettingsSnapshot) {
        self.stop();
        self.interrupted = false;
        self.expected_tab = Some(snap.tab_id());
        // Preserve category and native row order. No captured item addresses.
        for tab in
            std::iter::once(snap.tab_id()).chain(snap.tabs.iter().map(|t| t.id).filter(|&id| id != snap.tab_id()))
        {
            for row in self.index.get(&tab).into_iter().flatten() {
                if row.unique && self.dirty(row.id) {
                    self.reverting.push_back(row.id);
                }
            }
        }
        self.interrupted = self.reverting.len() < self.count();
    }
    pub fn interrupted(&self) -> bool {
        self.interrupted
    }
    pub fn running(&self) -> bool {
        self.awaiting.is_some() || !self.reverting.is_empty()
    }
    pub fn stop(&mut self) {
        self.interrupted |= self.running();
        self.expected_tab = None;
        self.reverting.clear();
        self.awaiting = None;
    }
    pub fn next(&mut self, snap: &SettingsSnapshot) -> Option<RevertStep> {
        if self.awaiting.is_some() {
            return None;
        }
        while let Some(&id) = self.reverting.front() {
            if id.tab != snap.tab_id() {
                let tab = snap.tabs.iter().find(|tab| tab.id == id.tab);
                if let Some(tab) = tab {
                    self.expected_tab = Some(id.tab);
                    return Some(RevertStep::Tab(tab.index));
                }
                self.stop();
                return None;
            }
            if !self.dirty(id) {
                self.reverting.pop_front();
                continue;
            }
            let Some(mutation) = self.revert(snap, id) else {
                self.stop();
                return None;
            };
            self.reverting.pop_front();
            self.awaiting = Some(id);
            return Some(RevertStep::Write(mutation));
        }
        self.expected_tab = None;
        None
    }
    pub fn jump(&mut self, id: RowId) {
        self.destination = Some(id);
    }
    pub fn arrival(&mut self, snap: &SettingsSnapshot) -> Option<usize> {
        snap.unique(self.destination.take()?).map(|i| i.ptr)
    }
}

pub(super) struct Section<'a> {
    pub title: &'a str,
    pub top: f32,
    pub first: usize,
}

pub(super) struct Row<'a> {
    pub item: Option<&'a SettingItemInfo>,
    pub id: RowId,
    pub title: &'a str,
    pub top: f32,
    pub navigable: bool,
}

pub(super) struct Projection<'a> {
    pub sections: Vec<Section<'a>>,
    pub rows: Vec<Row<'a>>,
    pub height: f32,
}

impl<'a> Projection<'a> {
    pub fn new(snap: &'a SettingsSnapshot, session: &'a Session, query: &str) -> Self {
        let mut view = Self { sections: vec![], rows: vec![], height: 0. };
        let term = query.trim().to_lowercase();
        let mut active = session.index.get(&snap.tab_id()).into_iter().flatten();
        for sec in &snap.sections {
            let first = view.rows.len();
            for item in &sec.items {
                let entry = active.next();
                if !term.is_empty() && !entry.is_some_and(|r| r.terms.contains(&term)) {
                    continue;
                }
                if view.rows.len() == first {
                    view.header(&sec.title);
                }
                view.rows.push(Row {
                    item: Some(item),
                    id: snap.id(item),
                    title: &item.title,
                    top: view.height,
                    navigable: editable(item),
                });
                view.height += ROW_PITCH;
            }
            if view.rows.len() > first {
                view.height += SECTION_GAP;
            }
        }
        if !term.is_empty() {
            for tab in snap.tabs.iter().filter(|tab| tab.index != snap.active_tab) {
                let first = view.rows.len();
                for entry in session.index.get(&tab.id).into_iter().flatten() {
                    if !entry.unique || !entry.terms.contains(&term) {
                        continue;
                    }
                    if view.rows.len() == first {
                        view.header(&tab.label);
                    }
                    view.rows.push(Row {
                        item: None,
                        id: entry.id,
                        title: &entry.title,
                        top: view.height,
                        navigable: true,
                    });
                    view.height += ROW_PITCH;
                }
                if view.rows.len() > first {
                    view.height += SECTION_GAP;
                }
            }
        }
        view
    }

    fn header(&mut self, title: &'a str) {
        if title.is_empty() {
            return;
        }
        self.sections.push(Section { title, top: self.height, first: self.rows.len() });
        self.height += SECTION_H;
    }

    pub fn current(&self, scroll: f32) -> usize {
        self.sections.iter().rposition(|sec| sec.top <= scroll + 1.).unwrap_or(0)
    }

    pub fn navigate(&self, current: Option<usize>, keys: MenuKeys) -> Option<usize> {
        let valid = |i: &usize| self.rows[*i].navigable;
        let mut order = (0..self.rows.len()).filter(valid);
        match current {
            Some(i) if keys.up => order.rev().find(|&j| j < i).or(Some(i)),
            Some(i) if keys.down => order.find(|&j| j > i).or(Some(i)),
            Some(i) => Some(i),
            None if keys.up => order.next_back(),
            None => order.next(),
        }
    }

    pub fn reveal(&self, i: usize, scroll: f32, viewport: f32) -> f32 {
        let top = self.rows[i].top;
        scroll.min(top).max(top + ROW_PITCH - viewport)
    }
}

#[derive(Default)]
pub(crate) struct MutationQueue(VecDeque<Queued>);

#[derive(Clone, Copy)]
pub(crate) struct Queued {
    pub mutation: SettingsMutation,
    vm: usize,
    generation: u64,
    tab: usize,
    pengvin: bool,
    ptr: usize,
    id: RowId,
    kind: std::mem::Discriminant<SettingValueKind>,
    step: Option<i128>,
}

fn step_key(kind: &SettingValueKind) -> Option<i128> {
    match kind {
        SettingValueKind::Int { step, .. } | SettingValueKind::IntSlider { step, .. } => Some(*step),
        SettingValueKind::Float { step, .. } => Some(i128::from(step.to_bits())),
        _ => None,
    }
}

impl MutationQueue {
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn push(&mut self, snap: &SettingsSnapshot, mutation: SettingsMutation) {
        use SettingsMutation::*;
        let item = match mutation {
            TriggerPengvinAction { action_hash } => {
                let mut hits = snap.items().filter(|i| i.action_hash == action_hash && editable(i));
                let first = hits.next();
                if hits.next().is_some() {
                    return;
                }
                first
            }
            SetBool { ptr, .. }
            | SetU8 { ptr, .. }
            | SetInt { ptr, .. }
            | SetInt64 { ptr, .. }
            | SetFloat { ptr, .. }
            | SetHashEnumIndex { ptr, .. }
            | TriggerAction { ptr }
            | RestoreFocused { ptr, .. } => snap.items().find(|i| i.ptr == ptr),
        };
        let Some(row) = item.filter(|i| editable(i)) else {
            return;
        };
        let request = Queued {
            mutation,
            vm: snap.vm_ptr,
            tab: snap.active_tab,
            pengvin: snap.is_pengvin,
            generation: crate::fwui_hooks::settings_list_generation(),
            ptr: row.ptr,
            id: snap.id(row),
            kind: std::mem::discriminant(&row.kind),
            step: step_key(&row.kind),
        };
        if let Some(last) = self.0.back_mut()
            && last.id == request.id
            && last.ptr == row.ptr
            && std::mem::discriminant(&last.mutation) == std::mem::discriminant(&mutation)
            && matches!(mutation, SetFloat { .. } | SetInt { .. } | SetU8 { .. } | SetInt64 { .. })
        {
            *last = request;
        } else {
            self.0.push_back(request);
        }
    }

    pub fn pop(&mut self, enter_held: bool) -> Option<Queued> {
        // Host action dispatch rejects captured Enter until the physical key is released.
        if enter_held
            && self.0.front().is_some_and(|q| matches!(q.mutation, SettingsMutation::TriggerPengvinAction { .. }))
        {
            return None;
        }
        self.0.pop_front()
    }
}

impl Queued {
    // Must run under with_settings_vm. A pointer and generation alone cannot
    // detect in-place changes to enabled state, binding, width or bounds.
    pub fn apply(self, mem: Memory, vm: usize) -> bool {
        if self.vm != vm || self.generation != crate::fwui_hooks::settings_list_generation() {
            return false;
        }
        let Some(raw) = copy_settings_vm(mem, vm) else {
            return false;
        };
        if !self.valid(&raw) || self.generation != crate::fwui_hooks::settings_list_generation() {
            return false;
        }
        // Numeric On/Off aliases are presented as toggles, but still use their
        // original integer observer and storage width.
        let mutation = match self.mutation {
            SettingsMutation::SetBool { ptr, value } if self.id.width.0 => {
                SettingsMutation::SetU8 { ptr, value: u8::from(value) }
            }
            SettingsMutation::SetBool { ptr, value } if !matches!(self.id.template, TPL_BOOL | TPL_BOOL_ALT) => {
                SettingsMutation::SetInt { ptr, value: i32::from(value) }
            }
            m => m,
        };
        apply_settings_mutation(mem, mutation)
    }

    fn valid(&self, raw: &RawSettings) -> bool {
        use SettingValueKind::*;
        use SettingsMutation::*;
        if raw.active_tab != self.tab
            || raw.is_pengvin != self.pengvin
            || raw.tabs.get(self.tab).map(|t| t.id) != Some(self.id.tab)
        {
            return false;
        }
        let group = raw
            .sections
            .first()
            .and_then(|(_, rows)| rows.first())
            .filter(|r| self.pengvin && r.action_hash == crate::custom_pengvin::MODS_BACK)
            .map_or(0, |row| row.native.section);
        let Some(row) = raw.sections.iter().flat_map(|(_, rows)| rows).find(|row| row.item_ptr == self.ptr) else {
            return false;
        };
        if row.disabled
            || row.state != 0
            || row.native.section != self.id.section
            || group != self.id.group
            || row.native.title != self.id.title
            || row.tpl != self.id.template
            || row.format_hash != self.id.format
            || row.alt_format_hash != self.id.alt
            || row.action_hash != self.id.action
            || self.kind != std::mem::discriminant(&row.kind)
            || self.step != step_key(&row.kind)
            || (row.is_u8, row.is_64bit, row.native.unsigned) != self.id.width
        {
            return false;
        }
        match (self.mutation, &row.kind) {
            (RestoreFocused { vm_ptr, .. }, _) => vm_ptr == self.vm && row.native.reset_focused,
            (TriggerPengvinAction { action_hash }, Action) => self.pengvin && action_hash != 0,
            (TriggerAction { .. }, Action) => !self.pengvin,
            (SetBool { .. }, Bool(_)) => !row.is_64bit,
            (SetFloat { value, .. }, Float { min, max, .. }) => value.is_finite() && (*min..=*max).contains(&value),
            (SetHashEnumIndex { idx, .. }, HashEnum { max, .. }) => (0..=*max).contains(&idx),
            (m, Int { min, max, .. } | IntSlider { min, max, .. }) => {
                let value = match m {
                    SetU8 { value, .. } if row.is_u8 => i128::from(value),
                    SetInt64 { value, .. } if row.is_64bit => decode_wide(value.to_le_bytes(), row.native.unsigned),
                    SetInt { value, .. } if !row.is_64bit && !row.is_u8 => i128::from(value),
                    _ => return false,
                };
                (*min..=*max).contains(&value)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom_pengvin::test_action;

    fn snapshot(tab: usize, first: bool, second: bool) -> SettingsSnapshot {
        let sections = [first, second]
            .into_iter()
            .enumerate()
            .map(|(i, value)| {
                let mut item = test_action(0);
                item.native.section = i as u32 + 1;
                item.native.title = i as u32 + 10;
                item.title = ["Sound", "Brightness"][i].into();
                item.desc = ["Night listening", "Image level"][i].into();
                item.ptr = 44 + i;
                item.template_hash = TPL_BOOL;
                item.kind = SettingValueKind::Bool(value);
                item.display_value = if value { "On" } else { "Off" }.into();
                SettingsSectionInfo { title: ["Audio", "Display"][i].into(), items: vec![item] }
            })
            .collect();
        let tabs = (0..3)
            .map(|index| SettingsTabInfo {
                index,
                id: 100 + index as u32,
                label: format!("Category {index}"),
                ..Default::default()
            })
            .collect();
        SettingsSnapshot { vm_ptr: 500, active_tab: tab, sections, tabs, ..Default::default() }
    }

    #[test]
    fn search_projects_live_and_visited_only_and_resolves_after_rebuild() {
        let mut a = snapshot(0, false, false);
        a.sections[0].items[0].options.push("Whisper".into());
        let mut b = snapshot(1, true, true);
        b.sections[0].items[0].disabled = true;
        let mut session = Session::default();
        session.observe(&a, 1);
        session.observe(&b, 1);
        let view = Projection::new(&b, &session, "NiGhT");
        assert_eq!(view.rows.len(), 2);
        assert!(view.rows[0].item.is_some() && !view.rows[0].navigable);
        assert!(view.rows[1].item.is_none() && view.rows[1].navigable);
        assert_eq!(view.navigate(None, MenuKeys::default()), Some(1));
        assert_eq!(view.sections[1].title, "Category 0");
        assert_eq!(session.coverage(), 2);
        for (term, count) in [("audio", 2), ("Whisper", 1), ("off", 2), ("brightness", 2), ("unknown", 0)] {
            assert_eq!(Projection::new(&b, &session, term).rows.len(), count);
        }
        let target = view.rows[1].id;
        session.jump(target);
        a.sections[0].items[0].ptr = 1001;
        session.observe(&a, 1);
        assert_eq!(session.arrival(&a), Some(1001));
        session.jump(target);
        a.sections[0].items[0].native.title += 1;
        assert_eq!(session.arrival(&a), None);
        session.observe(&a, 2);
        assert_eq!(session.coverage(), 1);
    }

    #[test]
    fn section_anchors_keyboard_reveal_and_scroll_use_filtered_height() {
        let snap = snapshot(0, false, false);
        let mut session = Session::default();
        session.observe(&snap, 1);
        let view = Projection::new(&snap, &session, "");
        let second = &view.sections[1];
        assert_eq!(second.first, 1);
        assert_eq!(view.current(second.top), 1);
        assert_eq!(view.rows[second.first].top, second.top + SECTION_H);
        assert_eq!(view.reveal(second.first, 0., ROW_PITCH), second.top + SECTION_H);
        let filtered = Projection::new(&snap, &session, "display");
        assert_eq!((filtered.sections[0].first, filtered.sections[0].top), (0, 0.));
        assert_eq!(filtered.height, SECTION_H + ROW_PITCH + SECTION_GAP);
    }

    #[test]
    fn revert_all_waits_for_confirmed_readback_and_resolves_each_tab_afresh() {
        let mut session = Session::default();
        session.observe(&snapshot(0, false, false), 1);
        session.observe(&snapshot(1, false, false), 1);
        let a = snapshot(0, true, true);
        let mut b = snapshot(1, true, false);
        session.observe(&b, 1);
        session.observe(&a, 1);
        let first = a.id(&a.sections[0].items[0]);
        assert_eq!(session.count(), 3);
        assert_eq!(session.baseline(first), Some("Off"));
        let m = SettingsMutation::SetBool { ptr: 44, value: false };
        assert_eq!(session.revert(&a, first), Some(m));
        session.start(&a);
        assert_eq!(session.next(&a), Some(RevertStep::Write(m)));
        assert_eq!(session.next(&a), None);
        let a = snapshot(0, false, true);
        session.observe(&a, 1);
        assert_eq!(session.count(), 2);
        assert_eq!(session.next(&a), Some(RevertStep::Write(SettingsMutation::SetBool { ptr: 45, value: false })));
        let a = snapshot(0, false, false);
        session.observe(&a, 1);
        assert_eq!(session.next(&a), Some(RevertStep::Tab(1)));
        b.sections[0].items[0].ptr = 990;
        session.observe(&b, 1);
        assert_eq!(session.next(&b), Some(RevertStep::Write(SettingsMutation::SetBool { ptr: 990, value: false })));
        session.observe(&snapshot(1, false, false), 1);
        assert_eq!(session.count(), 0);
        assert!(!session.running());
    }

    #[test]
    fn revert_stops_on_rejection_and_excludes_ambiguous_disabled_and_preset_rows() {
        let mut session = Session::default();
        session.observe(&snapshot(0, false, false), 1);
        let mut changed = snapshot(0, true, true);
        session.observe(&changed, 1);
        session.start(&changed);
        assert!(session.next(&changed).is_some());
        session.observe(&changed, 1);
        assert!(!session.running());
        assert_eq!(session.count(), 2);
        let id = changed.id(&changed.sections[0].items[0]);
        changed.sections[0].items[0].disabled = true;
        assert!(session.revert(&changed, id).is_none());
        let duplicate = changed.sections[0].items[0].clone();
        changed.sections[0].items.push(duplicate);
        session.observe(&changed, 1);
        assert!(session.baseline(id).is_none());
        let mut host = snapshot(0, false, false);
        host.is_pengvin = true;
        host.sections[0].items[0].native.title = crate::custom_pengvin::GRAPHICS_PRESET;
        host.sections[1].items[0] = test_action(99);
        session.observe(&host, 1);
        assert!(session.original.is_empty());
    }

    #[test]
    fn focused_default_requires_identity_and_the_active_vm() {
        for pengvin in [false, true] {
            let mut snap = snapshot(0, false, true);
            snap.is_pengvin = pengvin;
            snap.vm_ptr = if pengvin { 707 } else { 809 };
            assert!(snap.restore_focused(None).is_none());
            snap.sections[1].items[0].native.reset_focused = true;
            let expected = Some(SettingsMutation::RestoreFocused { vm_ptr: snap.vm_ptr, ptr: 45 });
            assert_eq!(snap.restore_focused(None), expected);
            assert_eq!(snap.restore_focused(Some(45)), expected);
            assert_eq!(snap.restore_focused(Some(44)), None);
            snap.sections[1].items[0].disabled = true;
            assert_eq!(snap.restore_focused(None), None);
        }
    }

    #[test]
    fn mutation_validation_rechecks_type_width_identity_and_bounds_in_place() {
        let mut snap = snapshot(0, false, true);
        let item = &mut snap.sections[0].items[0];
        item.kind = SettingValueKind::Int { val: 4, min: 0, max: 8, step: 1 };
        let row = RawSetting {
            item_ptr: 44,
            tpl: item.template_hash,
            native: item.native,
            action_hash: 0,
            format_hash: 0,
            alt_format_hash: 0,
            disabled_hash: 0,
            title_hash: 10,
            desc_hash: 0,
            state: 0,
            disabled: false,
            is_64bit: false,
            is_u8: false,
            raw_fields: [0; 5],
            kind: item.kind.clone(),
        };
        let mut raw =
            RawSettings { active_tab: 0, is_pengvin: false, tabs: snap.tabs.clone(), sections: vec![(1, vec![row])] };
        let mut queue = MutationQueue::default();
        for value in [4, 6, 8] {
            queue.push(&snap, SettingsMutation::SetInt { ptr: 44, value });
        }
        queue.push(&snap, SettingsMutation::SetBool { ptr: 45, value: false });
        let q = queue.pop(false).unwrap();
        assert_eq!(q.mutation, SettingsMutation::SetInt { ptr: 44, value: 8 });
        assert!(q.valid(&raw));
        assert_eq!(queue.pop(false).unwrap().ptr, 45);
        assert!(queue.empty());
        raw.sections[0].1[0].is_u8 = true;
        assert!(!q.valid(&raw));
        raw.sections[0].1[0].is_u8 = false;
        raw.sections[0].1[0].native.title = 500;
        assert!(!q.valid(&raw));
        raw.sections[0].1[0].native.title = 10;
        raw.sections[0].1[0].state = 1;
        assert!(!q.valid(&raw));
        raw.sections[0].1[0].state = 0;
        raw.sections[0].1[0].kind = SettingValueKind::Int { val: 4, min: 0, max: 6, step: 1 };
        assert!(!q.valid(&raw));
        raw.sections[0].1[0].kind = SettingValueKind::Bool(false);
        assert!(!q.valid(&raw));
    }
}
