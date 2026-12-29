-- Survival Cross v0.2.12 — Minimalist shoulder-anchored cross weapon/item selector & corner HUD.
-- Supports both pure-white silhouettes (default) and full-color native icons (`wheel_color_icons`).
-- Disables weapon-wheel slow-mo and blur (`1.0x`, `blur=false`) for snappy real-time selection.

viui.config.set_wheel_fx(1.0, false, true)

local smooth_x = nil
local smooth_y = nil
local open_alpha = 0.0
local last_frame = -10
local last_hov_slot = nil

local function ensure_fonts()
    if not viui.fonts.load("cond", "assets/NotoSans-Condensed.ttf") then
        viui.fonts.load("cond", "assets/NotoSans-CondensedMedium.ttf")
    end
end

local function with_alpha(col, a)
    return { col[1], col[2], col[3], a }
end

local function clamp(v, lo, hi)
    if v < lo then return lo end
    if v > hi then return hi end
    return v
end

local function point_in_rect(px, py, rx, ry, rw, rh)
    return px >= rx and py >= ry and px <= rx + rw and py <= ry + rh
end

local WHITE = { 1, 1, 1, 1.0 }
local GLASS = { 12/255, 13/255, 15/255, 0.70 }
local SHADOW = { 0.01, 0.015, 0.02, 0.62 }

local function numeral(d, x, y, text, size, color, align, s)
    local offset = math.max(1, 1.4 * s)
    d.font_text("cond", x + offset, y + offset, text, size, with_alpha(SHADOW, color[4] * 0.68), align)
    d.font_text("cond", x, y, text, size, color, align)
end

-- Tapered center-weighted hairline divider (fades cleanly to zero at both ends).
local function tapered_vdivider(d, x, y, h, col)
    local zero = with_alpha(col, 0)
    local mid = h * 0.5
    d.gradient(x, y, 1, mid, zero, zero, col, col)
    d.gradient(x, y + mid, 1, mid, col, col, zero, zero)
end

local function tapered_hdivider(d, x, y, w, col)
    local zero = with_alpha(col, 0)
    local mid = w * 0.5
    d.gradient(x, y, mid, 1, zero, col, col, zero)
    d.gradient(x + mid, y, mid, 1, col, zero, zero, col)
end

-- Double-ring circular keycap prompt badge (matches clean circular console/PC glyph look).
local function draw_keycap_ring(d, cx, cy, label, color, s)
    local r_out = 14 * s
    local r_in = 10.5 * s
    d.circle(cx, cy, r_out, with_alpha(SHADOW, color[4] * 0.44), 0)
    d.circle(cx, cy, r_out, with_alpha(color, color[4] * 0.94), math.max(1, 1.5 * s))
    d.circle(cx, cy, r_in, with_alpha(color, color[4] * 0.56), math.max(0.8, 0.9 * s))
    d.font_text("cond", cx, cy - 11 * s, label, 16 * s, color, 1)
end

-- Parse total ammo count from quick-select sublabel ("30 / 68" -> "98") or count_text.
-- Strictly gated on count_text so cycle-only sublabels ("(1 / 3)") never turn into bogus counts.
local function parse_total_ammo(sl)
    if not sl.count_text or sl.count_text == "" then
        return ""
    end
    if sl.sublabel and sl.sublabel ~= "" then
        local a, b = string.match(sl.sublabel, "^(%d+)%s*/%s*(%d+)")
        if a and b then
            return tostring(tonumber(a) + tonumber(b))
        end
    end
    return sl.count_text
end

local function draw_cell(d, c, alpha, selected, use_color_icons, s)
    local x, y, w, h = c.x, c.y, c.w, c.h
    local arm_dir = c.arm_dir
    local is_horiz = (arm_dir == "left" or arm_dir == "right")
    local base_a = c.occupied and GLASS[4] or (GLASS[4] * 0.80)
    local glass = with_alpha(GLASS, base_a * alpha)
    local edge = with_alpha(GLASS, 0.06 * alpha)

    local function fill_glass(rx, ry, rw, rh)
        if rw <= 0 or rh <= 0 then return end
        if not c.is_outer then
            d.rect(rx, ry, rw, rh, glass, 0)
        elseif arm_dir == "left" then
            d.gradient(rx, ry, rw, rh, edge, glass, glass, edge)
        elseif arm_dir == "right" then
            d.gradient(rx, ry, rw, rh, glass, edge, edge, glass)
        elseif arm_dir == "up" then
            d.gradient(rx, ry, rw, rh, edge, edge, glass, glass)
        else
            d.gradient(rx, ry, rw, rh, glass, glass, edge, edge)
        end
    end

    if not c.occupied then
        fill_glass(x, y, w, h)
        -- Subtle tapered hairline divider on inner seam even for empty slots.
        local div = with_alpha(WHITE, 0.11 * alpha)
        if arm_dir == "left" then
            tapered_vdivider(d, x + w - 1, y, h, div)
        elseif arm_dir == "right" then
            tapered_vdivider(d, x, y, h, div)
        elseif arm_dir == "up" then
            tapered_hdivider(d, x, y + h - 1, w, div)
        else
            tapered_hdivider(d, x, y, w, div)
        end
        return
    end

    -- Compute crisp icon box with balanced padding and room for bottom-right numerals / dots.
    local cyc_t = c.cyc_t or 0
    local cyc_i = c.cyc_i or 0
    local iw, ih
    if is_horiz then
        iw = 126 * s
        ih = 79 * s
    else
        iw = 84 * s
        ih = 53 * s
    end
    local dot_nudge = 0
    if is_horiz and cyc_t > 1 then
        dot_nudge = arm_dir == "left" and (5 * s) or (-5 * s)
    end
    local ix = x + (w - iw) * 0.5 + dot_nudge
    local iy = y + (h - ih) * 0.5 - (is_horiz and 2 * s or 5 * s)

    -- Dual icon mode: native full-color icons ONLY when explicitly enabled.
    local drew_native = false
    if use_color_icons then
        if c.slot_idx and d.wheel_icon then
            drew_native = d.wheel_icon(c.slot_idx, ix, iy, iw, ih, alpha)
        elseif c.med_idx and d.medicine_icon then
            drew_native = d.medicine_icon(c.med_idx, ix, iy, iw, ih, alpha)
        end
    end

    if drew_native then
        -- Feathered perimeter smoky glass bands + whisper-soft glaze so native color icons
        -- keep full vibrancy while integrating seamlessly into the glass cross (no hard holes).
        local g_outer = with_alpha(GLASS, 0.64 * alpha)
        local g_inner = with_alpha(GLASS, 0.12 * alpha)
        local glaze = with_alpha(GLASS, 0.08 * alpha)
        if iy > y then
            d.gradient(x, y, w, iy - y, g_outer, g_outer, g_inner, g_inner)
        end
        if y + h > iy + ih then
            d.gradient(x, iy + ih, w, (y + h) - (iy + ih), g_inner, g_inner, g_outer, g_outer)
        end
        if ix > x then
            d.gradient(x, iy, ix - x, ih, g_outer, g_inner, g_inner, g_outer)
        end
        if x + w > ix + iw then
            d.gradient(ix + iw, iy, (x + w) - (ix + iw), ih, g_inner, g_outer, g_outer, g_inner)
        end
        d.rect(ix, iy, iw, ih, glaze, 0)
        if selected then
            local glow_hi = with_alpha(WHITE, 0.24 * alpha)
            local glow_lo = with_alpha(WHITE, 0.04 * alpha)
            if iy > y then
                d.gradient(x, y, w, iy - y, glow_hi, glow_hi, glow_lo, glow_lo)
            end
            if y + h > iy + ih then
                d.gradient(x, iy + ih, w, (y + h) - (iy + ih), glow_lo, glow_lo, glow_hi, glow_hi)
            end
        end
    else
        -- Monochrome pure-white silhouette mode: full continuous smoky glass + silver wash behind icon.
        fill_glass(x, y, w, h)
        if selected then
            if arm_dir == "left" then
                d.gradient(
                    x, y, w, h,
                    with_alpha(WHITE, 0.24 * alpha), with_alpha(WHITE, 0.34 * alpha),
                    with_alpha(WHITE, 0.14 * alpha), with_alpha(WHITE, 0.08 * alpha)
                )
            elseif arm_dir == "right" then
                d.gradient(
                    x, y, w, h,
                    with_alpha(WHITE, 0.34 * alpha), with_alpha(WHITE, 0.24 * alpha),
                    with_alpha(WHITE, 0.08 * alpha), with_alpha(WHITE, 0.14 * alpha)
                )
            else
                d.gradient(
                    x, y, w, h,
                    with_alpha(WHITE, 0.32 * alpha), with_alpha(WHITE, 0.32 * alpha),
                    with_alpha(WHITE, 0.10 * alpha), with_alpha(WHITE, 0.10 * alpha)
                )
            end
        end
    end

    -- Crisp selection rails (bright top + bottom lines, subtle inner divider, open outer edge)
    -- vs. subtle center-weighted tapered dividers on unselected cells (no wireframe boxes!).
    if selected then
        local bright_top = with_alpha(WHITE, 0.96 * alpha)
        local bright_bot = with_alpha(WHITE, 0.90 * alpha)
        d.rect(x, y, w, math.max(1, 1.8 * s), bright_top, 0)
        d.rect(x, y + h - math.max(1, 1.6 * s), w, math.max(1, 1.6 * s), bright_bot, 0)
        local inner_seam = with_alpha(WHITE, 0.28 * alpha)
        if arm_dir == "left" then
            tapered_vdivider(d, x + w - 1, y, h, inner_seam)
        elseif arm_dir == "right" then
            tapered_vdivider(d, x, y, h, inner_seam)
        elseif arm_dir == "up" then
            tapered_hdivider(d, x, y + h - 1, w, inner_seam)
        else
            tapered_hdivider(d, x, y, w, inner_seam)
        end
    else
        local div = with_alpha(WHITE, 0.16 * alpha)
        if arm_dir == "left" then
            tapered_vdivider(d, x + w - 1, y, h, div)
        elseif arm_dir == "right" then
            tapered_vdivider(d, x, y, h, div)
        elseif arm_dir == "up" then
            tapered_hdivider(d, x, y + h - 1, w, div)
            if c.is_outer then
                tapered_hdivider(d, x, y, w, with_alpha(WHITE, 0.08 * alpha))
            end
        else
            tapered_hdivider(d, x, y, w, div)
            if c.is_outer then
                tapered_hdivider(d, x, y + h - 1, w, with_alpha(WHITE, 0.08 * alpha))
            end
        end
    end

    -- Directional cycle carets (tiny crisp triangles) on multi-item cells only.
    if cyc_t > 1 then
        local mx = x + w * 0.5
        local caret_col = with_alpha(WHITE, (selected and 0.96 or 0.78) * alpha)
        if cyc_i > 1 then
            d.triangle(mx - 4 * s, y + 10 * s, mx, y + 6 * s, mx + 4 * s, y + 10 * s, caret_col)
        end
        if cyc_i < cyc_t then
            d.triangle(mx - 4 * s, y + h - 10 * s, mx, y + h - 6 * s, mx + 4 * s, y + h - 10 * s, caret_col)
        end
    end

    -- Vertical cycle dots along outer edge of multi-item cells.
    if cyc_t > 1 and cyc_t <= h * 0.55 then
        local dot_x = arm_dir == "left" and (x + 11 * s) or (x + w - 11 * s)
        local gap = math.min(11 * s, h * 0.42 / (cyc_t - 1))
        local sy = y + (h - (cyc_t - 1) * gap) * 0.5 - 3 * s
        for i = 1, cyc_t do
            local current = (i == cyc_i)
            local radius = math.min((current and 3.4 or 2.0) * s, gap * 0.42)
            d.circle(dot_x, sy + (i - 1) * gap, radius, with_alpha(WHITE, (current and 1.0 or 0.55) * alpha), 0)
        end
    end

    -- Pure-white technical silhouette PNG rendered ON TOP of glass & selection wash.
    if not drew_native and c.icon then
        local sh_off = math.max(1, 1.5 * s)
        d.image(c.icon, ix + sh_off, iy + sh_off, iw, ih, with_alpha(SHADOW, 0.35 * alpha))
        d.image(c.icon, ix, iy, iw, ih, with_alpha(WHITE, alpha))
    end

    -- Total ammo / consumable count numeral in bottom-right corner.
    if c.count ~= "" then
        numeral(d, x + w - 10 * s, y + h - 31 * s, c.count, 27 * s, with_alpha(WHITE, alpha), 2, s)
    end
end

function on_render_weapon_panel(ctx)
    local w = ctx.wheel
    if not w or not w.open then
        open_alpha = 0.0
        last_hov_slot = nil
        return false
    end
    ensure_fonts()

    local d = viui.draw
    local sw, sh = ctx.screen.width, ctx.screen.height
    local s = math.min(sh / 1080.0, sw / 1920.0)
    local dt = (ctx.time and ctx.time.dt) or 0.016
    local frame = (ctx.time and ctx.time.frame) or 0
    local use_color_icons = (w.color_icons == true)

    -- Smooth open fade-in & reset smoothing after wheel was closed.
    if frame > last_frame + 4 then
        open_alpha = 0.72
        smooth_x = nil
        smooth_y = nil
        last_hov_slot = nil
    end
    last_frame = frame
    local k = 1.0 - math.exp(-dt * 18.0)
    open_alpha = clamp(open_alpha + (1.0 - open_alpha) * k, 0.0, 1.0)

    -- Exact reference cell proportions: horizontal 150x100 (3:2), center & vertical 100x100 (1:1).
    local cw_h, ch_h = 150 * s, 100 * s
    local cw_v, ch_v = 100 * s, 100 * s
    local half_width = cw_h * 2 + cw_v * 0.5
    local max_x = sw - half_width - 24 * s
    local min_y = ch_h * 0.5 + ch_v * 3 + 16 * s
    local max_y = sh - ch_h * 0.5 - ch_v * 2 - 16 * s

    -- Anchor cleanly in the right-open space beside the player's shoulder.
    local target_x = sw * 0.72
    local target_y = sh * 0.50
    if ctx.player and ctx.player.on_screen then
        target_x = ctx.player.screen_x * sw + 440 * s
        target_y = ctx.player.screen_y * sh + 8 * s
    end
    target_x = clamp(target_x, sw * 0.62, max_x)
    target_y = clamp(target_y, min_y, max_y)

    if not smooth_x then
        smooth_x = target_x
        smooth_y = target_y
    else
        smooth_x = smooth_x + (target_x - smooth_x) * k
        smooth_y = smooth_y + (target_y - smooth_y) * k
    end

    local cx = clamp(smooth_x + (1 - open_alpha) * 20 * s, half_width + 24 * s, max_x)
    local cy = clamp(smooth_y, min_y, max_y)
    local px, py = ctx.pointer.x, ctx.pointer.y
    local click = ctx.pointer.left_pressed
    local is_items = (w.tab == "items")

    -- The four arms share a single smoky center junction.
    local jx = cx - cw_v * 0.5
    local jy = cy - ch_h * 0.5
    d.rect(jx, jy, cw_v, ch_h, with_alpha(GLASS, GLASS[4] * open_alpha), 0)

    -- Build flush 4-arm cross cell map tied 1:1 to QuickSelect slot indices (1..8) + Medicine.
    local cells = {}
    local function add_slot(slot_idx, x, y, cw, ch, is_outer, arm_dir)
        local sl = w.slots and w.slots[slot_idx]
        local occupied = (sl and sl.occupied) and true or false
        local icon = (occupied and sl.icon_kind and sl.icon_kind ~= "") and ("assets/" .. sl.icon_kind .. ".png") or nil
        local raw_name = (sl and sl.item_name and sl.item_name ~= "") and sl.item_name or (sl and sl.label or "")
        local label = occupied and raw_name or ""
        local cnt = occupied and parse_total_ammo(sl) or ""
        cells[#cells + 1] = {
            slot_idx = slot_idx,
            x = x, y = y, w = cw, h = ch,
            occupied = occupied,
            icon = icon, label = label, count = cnt,
            cyc_i = sl and sl.cycle_index or 0,
            cyc_t = sl and sl.cycle_total or 0,
            is_outer = is_outer, arm_dir = arm_dir,
        }
    end
    local function add_med(med_idx, x, y, cw, ch, is_outer, arm_dir)
        local m = w.medicine and w.medicine[med_idx]
        local present = (m and m.present) and true or false
        local icon = present and (med_idx == 1 and "assets/medkit.png" or "assets/boost.png") or nil
        local label = (present and m.label and m.label ~= "") and m.label or (med_idx == 1 and "Health Kit" or "Boost")
        local cnt = (present and m.qty and m.qty ~= "") and m.qty or ""
        cells[#cells + 1] = {
            med_idx = med_idx,
            x = x, y = y, w = cw, h = ch,
            occupied = present,
            icon = icon, label = label, count = cnt,
            is_outer = is_outer, arm_dir = arm_dir,
        }
    end

    if not is_items then
        -- WEAPONS cross: LEFT=Longarms(7,5), RIGHT=Sidearms(1,2), UP=Equip/Explosives/Medkit, DOWN=Unarmed/Melee
        add_slot(5, jx - cw_h,        jy, cw_h, ch_h, false, "left")
        add_slot(7, jx - cw_h * 2,    jy, cw_h, ch_h, true,  "left")
        add_slot(1, jx + cw_v,        jy, cw_h, ch_h, false, "right")
        add_slot(2, jx + cw_v + cw_h, jy, cw_h, ch_h, true,  "right")
        add_med(1,  jx, jy - ch_v,        cw_v, ch_v, false, "up")
        add_slot(8, jx, jy - ch_v * 2,    cw_v, ch_v, false, "up")
        add_slot(4, jx, jy - ch_v * 3,    cw_v, ch_v, true,  "up")
        add_slot(3, jx, jy + ch_h,        cw_v, ch_v, false, "down")
        add_slot(6, jx, jy + ch_h + ch_v, cw_v, ch_v, true,  "down")
    else
        -- ITEMS cross: LEFT=Glasses/Armor, RIGHT=Hat/Outfits, UP=Mask/Gear/Smokes, DOWN=Accessory/Boost
        add_slot(7, jx - cw_h,        jy, cw_h, ch_h, false, "left")
        add_slot(6, jx - cw_h * 2,    jy, cw_h, ch_h, true,  "left")
        add_slot(3, jx + cw_v,        jy, cw_h, ch_h, false, "right")
        add_slot(4, jx + cw_v + cw_h, jy, cw_h, ch_h, true,  "right")
        add_slot(1, jx, jy - ch_v,        cw_v, ch_v, false, "up")
        add_slot(2, jx, jy - ch_v * 2,    cw_v, ch_v, false, "up")
        add_slot(8, jx, jy - ch_v * 3,    cw_v, ch_v, true,  "up")
        add_slot(5, jx, jy + ch_h,        cw_v, ch_v, false, "down")
        add_med(2,  jx, jy + ch_h + ch_v, cw_v, ch_v, true,  "down")
    end

    local hov_cell = nil
    for _, c in ipairs(cells) do
        if c.occupied and point_in_rect(px, py, c.x, c.y, c.w, c.h) then
            hov_cell = c
            break
        end
    end

    -- Sync hovered cell back to the engine's real HUD_QUICK_SELECT slot!
    if hov_cell and hov_cell.slot_idx and hov_cell.slot_idx ~= last_hov_slot then
        last_hov_slot = hov_cell.slot_idx
        viui.actions.select_wheel_slot(hov_cell.slot_idx)
    end

    -- Forward scroll wheel notches to cycle items/longarms/outfits in the active slot.
    if ctx.pointer.wheel and ctx.pointer.wheel ~= 0 then
        viui.actions.cycle_wheel_slot(ctx.pointer.wheel < 0 and 1 or -1)
    end

    local active_slot_idx = hov_cell and hov_cell.slot_idx or w.selected_slot or last_hov_slot or 1
    for _, c in ipairs(cells) do
        local is_hov = (hov_cell == c) or (not hov_cell and c.slot_idx and c.slot_idx == active_slot_idx)
        draw_cell(d, c, open_alpha, is_hov, use_color_icons, s)
        if click and hov_cell == c then
            if c.slot_idx then
                viui.actions.activate_wheel_slot(c.slot_idx)
            elseif c.med_idx == 1 then
                viui.actions.use_health()
            elseif c.med_idx == 2 then
                viui.actions.use_boost()
            end
        end
    end

    -- Minimal double-ring circular keycap prompt directly beneath the right arm (no heavy black bar).
    local active_cell = hov_cell
    if not active_cell then
        for _, c in ipairs(cells) do
            if c.occupied and c.slot_idx and c.slot_idx == active_slot_idx then
                active_cell = c
                break
            end
        end
    end

    local prompt_x = jx + cw_v + 18 * s
    local prompt_y = jy + ch_h + 14 * s
    local badge_cy = prompt_y + 14 * s
    local function prompt(x, key, label, text_alpha, max_w)
        local col = with_alpha(WHITE, text_alpha * open_alpha)
        draw_keycap_ring(d, x + 14 * s, badge_cy, key, col, s)
        local size = 22 * s
        size = size * math.min(1, max_w * s / math.max(1, d.font_measure("cond", label, size)))
        numeral(d, x + 36 * s, badge_cy - size * 0.58, label, size, col, 0, s)
    end
    prompt(prompt_x, "E", is_items and "TOGGLE ITEM" or "SWAP WEAPON", 0.96, 136)
    prompt(prompt_x + 178 * s, "R", is_items and "WEAPONS" or "ITEMS", 0.72, 92)

    -- Show matched active/hovered item name cleanly below without stale leaks or dark strip.
    local name_text = ""
    if active_cell and active_cell.label and active_cell.label ~= "" then
        name_text = active_cell.label
    elseif not hov_cell and w.selected_slot and w.center_title and w.center_title ~= "" then
        name_text = w.center_title
    end
    if name_text ~= "" then
        if active_cell and active_cell.cyc_t and active_cell.cyc_t > 1 then
            name_text = name_text .. string.format("  (%d/%d)", active_cell.cyc_i or 1, active_cell.cyc_t)
        end
        numeral(d, prompt_x, prompt_y + 34 * s, name_text, 20 * s, with_alpha(WHITE, 0.88 * open_alpha), 0, s)
    end
    return true
end

-- The host registers the quick-select panel under the wheel hook.
on_render_wheel = on_render_weapon_panel

function on_render_hud(ctx)
    local h = ctx.hud
    if not h or not h.ready or not h.gameplay_active then
        return false
    end
    if h.mode == "OFF" or h.mode == "off" then
        return false
    end
    local is_unarmed = (h.active_weapon == nil or string.lower(h.active_weapon) == "unarmed")
    local is_dynamic = (h.mode == nil or string.lower(h.mode) == "dynamic")
    local show_vitals = not is_dynamic or h.show_vitals
    local show_stamina = not is_dynamic or h.show_stamina
    local show_weapon = not is_dynamic or h.show_weapon
    if not show_vitals and not show_stamina and (is_unarmed or not show_weapon) then
        return true
    end

    local d = viui.draw
    local sw, sh = ctx.screen.width, ctx.screen.height
    local s = math.min(sh / 1080.0, sw / 1920.0)
    local cx, cy = sw - 208 * s, sh - 134 * s

    -- Whisper-soft diffused backing so bright walls stay crisp without a dark smudge blob.
    for i = 1, 10 do
        d.circle(cx - 32 * s, cy + 8 * s, (54 + i * 9) * s, with_alpha(SHADOW, 0.018), 0)
    end

    -- Segmented C-shaped arc spanning -0.38*pi .. +0.62*pi with crisp dark radial notches.
    local a0, a1 = -math.pi * 0.38, math.pi * 0.62
    local span = a1 - a0
    local function draw_notches(ri, ro)
        for seg = 1, 4 do
            local ang = a0 + span * (seg / 5.0)
            local x0 = cx + math.cos(ang) * (ri - 1.5 * s)
            local y0 = cy + math.sin(ang) * (ri - 1.5 * s)
            local x1 = cx + math.cos(ang) * (ro + 1.5 * s)
            local y1 = cy + math.sin(ang) * (ro + 1.5 * s)
            d.line(x0, y0, x1, y1, with_alpha(SHADOW, 0.88), math.max(1.5, 2.2 * s))
        end
    end
    local function arc(inner, outer, value, maximum, color, segmented)
        local ri, ro = inner * s, outer * s
        d.sector(cx, cy, ri - s, ro + 2 * s, a0, a1, with_alpha(SHADOW, 0.62))
        d.sector(cx, cy, ri, ro, a0, a1, { 1, 1, 1, 0.18 })
        local fraction = maximum > 0 and clamp(value / maximum, 0, 1) or 0
        if fraction > 0 then
            d.sector(cx, cy, ri, ro, a1 - span * fraction, a1, color)
        end
        if segmented then
            draw_notches(ri, ro)
        end
    end

    if show_vitals then
        arc(50, 58, h.health, h.max_health, WHITE, true)
        if h.armor > 0 then
            arc(42, 45.5, h.armor, 100, { 0.82, 0.85, 0.88, 0.94 }, false)
        end
    end

    if show_weapon and not is_unarmed then
        ensure_fonts()
        local icon = "assets/" .. h.weapon_icon .. ".png"
        -- Reserve room for wide counts before placing icon, framing hairlines, and pips.
        local loaded, reserve = h.ammo_loaded, h.ammo_total
        local split = cx + 6 * s
        if reserve >= 0 then
            split = math.min(split, cx + 32 * s - d.font_measure("cond", tostring(reserve), 25 * s))
        end
        local clip_w = loaded and d.font_measure("cond", tostring(loaded), 31 * s) or 0
        local ix = math.min(cx - 134 * s, split - clip_w - 102 * s)
        local iy = cy - 35 * s

        -- Subtle horizontal framing hairlines above and below the weapon icon.
        local line_col = with_alpha(WHITE, 0.22)
        d.line(ix - 18 * s, iy - 12 * s, cx + 22 * s, iy - 12 * s, line_col, math.max(1, 1.0 * s))
        d.line(ix - 18 * s, iy + 61 * s, cx - 22 * s, iy + 61 * s, line_col, math.max(1, 1.0 * s))

        d.image(icon, ix + 1.5 * s, iy + 1.5 * s, 86 * s, 53.75 * s, with_alpha(SHADOW, 0.65))
        d.image(icon, ix, iy, 86 * s, 53.75 * s, WHITE)

        -- Vertical ammo pips beneath weapon icon (loaded bright, remaining clip dim).
        local baseline = cy + 38 * s
        if loaded then
            local cap = (h.ammo_clip and h.ammo_clip > 0) and math.min(12, math.max(h.ammo_clip, loaded)) or math.min(12, loaded)
            local lit = math.min(cap, loaded)
            local step = 5.5 * s
            local left = ix + (86 * s - cap * step) * 0.5
            for i = 0, cap - 1 do
                local x = left + i * step
                d.rect(x, cy + 29 * s, 4 * s, 9 * s, with_alpha(SHADOW, 0.72), 0)
                local col = (i < lit) and WHITE or with_alpha(WHITE, 0.25)
                d.rect(x + 0.3 * s, cy + 29 * s, 3.4 * s, 8 * s, col, 0)
            end
        end
        if reserve >= 0 then
            numeral(d, split + 7 * s, baseline - 26 * s, tostring(reserve), 25 * s, with_alpha(WHITE, 0.74), 0, s)
            if loaded then
                d.line(split, baseline - 20 * s, split, baseline - 4 * s, WHITE, math.max(1, 1.5 * s))
            end
        end
        if loaded then
            numeral(d, split - 7 * s, baseline - 31 * s, tostring(loaded), 31 * s, WHITE, 2, s)
        end
        -- Compact melee/equipment icon + 4 crisp horizontal durability dashes below the arc.
        if h.weapon_icon == "equipment" or h.weapon_icon == "explosive" or h.weapon_icon == "melee" then
            d.image(icon, cx - 24 * s, cy + 64 * s, 48 * s, 30 * s, with_alpha(WHITE, 0.90))
            for i = 0, 3 do
                local dx = cx - 22 * s + i * 11.5 * s
                d.rect(dx, cy + 96 * s, 9 * s, 2.5 * s, with_alpha(WHITE, 0.85), 0)
            end
        end
    end

    if show_stamina or (show_vitals and h.focus_active) then
        local fraction = h.focus_active and h.focus / 100 or h.stamina / (h.max_stamina > 0 and h.max_stamina or 100)
        local x, y, width = cx - 51 * s, cy + 105 * s, 102 * s
        d.rect(x - s, y - s, width + 2 * s, 5 * s, with_alpha(SHADOW, 0.65), 0)
        d.rect(x, y, width, 3 * s, with_alpha(WHITE, 0.22), 0)
        d.rect(x, y, width * clamp(fraction, 0, 1), 3 * s, WHITE, 0)
    end

    return true
end
