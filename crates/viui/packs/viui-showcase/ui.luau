-- VIUI Showcase v0.1.6 — All-in-One Flagship Pack
-- Combines Ink & Blade Menus + Survival Cross Weapon/Item Cross & HUD + Neon Car Stereo Radio Deck.

do
-- Ink & Blade v0.2.9 — Unified self-contained dark ink-wash & torn xuan-paper UI pack.
-- Shares one canonical 16:9 shell across Transition, Pause (instant 0 ms Game tab),
-- Game drawer, Settings, PengVIn Mods, Help, Save/Load, Alert, and Photo Studio.

local INK_DARK = { 0.071, 0.078, 0.094, 1.0 }
local INK_TEXT = { 0.925, 0.914, 0.882, 1.0 }
local INK_MUTED = { 0.640, 0.632, 0.608, 1.0 }
local INK_HEADER = { 0.549, 0.580, 0.635, 1.0 }
local INK_VERMILION = { 0.722, 0.176, 0.169, 1.0 }
local WHITE = { 1.0, 1.0, 1.0, 1.0 }
local HAIRLINE = { 1.0, 1.0, 1.0, 0.10 }

local pause_tab = "command"
local pause_scroll_by_tab = { command = 0.0, game = 0.0 }
local last_pause_t = -10.0

local settings_state = { scroll = 0.0, dragging_id = nil, last_tab = nil, selected_id = nil, last_ctrl = "On Foot", first_tab = 1 }
local pengvin_state  = { scroll = 0.0, dragging_id = nil, last_tab = nil, selected_id = nil, last_ctrl = "On Foot", first_tab = 1 }

local function ensure_fonts()
    viui.fonts.load("serif", "assets/NotoSerif-Regular.ttf")
    viui.fonts.load("sans", "assets/NotoSans-CondensedMedium.ttf")
end

local function with_alpha(col, a)
    return { col[1], col[2], col[3], a }
end

local function point_in_rect(px, py, rx, ry, rw, rh)
    return px >= rx and py >= ry and px <= rx + rw and py <= ry + rh
end

local function clamp(v, lo, hi)
    if v < lo then return lo end
    if v > hi then return hi end
    return v
end

local function norm_wheel(w)
    if math.abs(w) >= 120 then
        return math.round(w / 120)
    end
    return w
end

local function fmt_dollars(n)
    local num = math.floor(tonumber(n) or 0)
    local neg = num < 0
    if neg then num = -num end
    local s = tostring(num)
    local out = ""
    local len = #s
    for i = 1, len do
        out = out .. string.sub(s, i, i)
        local rem = len - i
        if rem > 0 and rem % 3 == 0 then
            out = out .. ","
        end
    end
    return (neg and "-$" or "$") .. out
end

local function ink_layout(ctx)
    local sw, sh = ctx.screen.width, ctx.screen.height
    local s = math.min(sh / 1080.0, sw / 1920.0)
    local uw = math.min(sw, sh * (16.0 / 9.0))
    local ux = (sw - uw) * 0.5
    local nav_y = 28 * s
    local nav_h = 46 * s
    local list_x = ux + uw * 0.052
    local list_y = 138 * s
    local list_w = uw * 0.49
    local list_h = sh - list_y - 90 * s
    local div_x = ux + uw * 0.578
    local right_x = ux + uw * 0.618
    local right_w = ux + uw - right_x - uw * 0.052
    return {
        sw = sw, sh = sh, s = s, uw = uw, ux = ux,
        nav_x = ux + uw * 0.152, nav_y = nav_y, nav_h = nav_h, nav_w = uw * 0.696,
        rule_x = ux + uw * 0.04, rule_y = 108 * s, rule_w = uw * 0.92,
        list_x = list_x, list_y = list_y, list_w = list_w, list_h = list_h,
        div_x = div_x, right_x = right_x, right_w = right_w,
        sec_hdr_h = 42 * s, row_h = 72 * s, sec_gap = 12 * s,
        legend_y = sh - 58 * s,
    }
end

-- Keep the camera preview clear outside Photo Studio's controls.
local function draw_backdrop(d, ctx, x, y, w, h)
    x, y = x or 0, y or 0
    w, h = w or ctx.screen.width, h or ctx.screen.height
    local t = (ctx.time and ctx.time.elapsed) or 0
    local u, v = 0.055 + 0.05 * math.sin(t * 0.083), 0.045 + 0.04 * math.cos(t * 0.063)
    d.rect(x, y, w, h, { 0.028, 0.036, 0.052, 0.78 }, 0)
    d.image_uv("assets/ink_mist.png", x, y, w, h, u, v, u + 0.89, v + 0.91, with_alpha(WHITE, 0.54))
    local edge = { 0.012, 0.014, 0.023, 0.67 }
    local clear = with_alpha(edge, 0)
    local side, cap = w * 0.47, h * 0.40
    d.gradient(x, y, side, h, edge, clear, clear, edge)
    d.gradient(x + w - side, y, side, h, clear, edge, edge, clear)
    d.gradient(x, y, w, cap, edge, edge, clear, clear)
    d.gradient(x, y + h - cap, w, cap, clear, clear, edge, edge)
end

local function draw_hrule(d, x, y, w, alpha)
    local a = alpha or 0.44
    local half = w * 0.5
    d.gradient(x, y, half, 1.2,
        { 0.70, 0.68, 0.64, 0.0 },
        { 0.70, 0.68, 0.64, a },
        { 0.70, 0.68, 0.64, a },
        { 0.70, 0.68, 0.64, 0.0 }
    )
    d.gradient(x + half, y, half, 1.2,
        { 0.70, 0.68, 0.64, a },
        { 0.70, 0.68, 0.64, 0.0 },
        { 0.70, 0.68, 0.64, 0.0 },
        { 0.70, 0.68, 0.64, a }
    )
end

local function draw_scrollbar_divider(d, x, y, h, scroll, max_scroll, view_h, total_h, s)
    local line_w = math.max(1, 2 * s)
    local half = h * 0.5
    local tip = with_alpha(INK_TEXT, 0)
    local center = with_alpha(INK_TEXT, 0.68)
    d.gradient(x, y, line_w, half, tip, tip, center, center)
    d.gradient(x, y + half, line_w, half, center, center, tip, tip)
    if max_scroll > 2 and total_h > view_h then
        local thumb_h = clamp((view_h / total_h) * h, 48 * s, h * 0.75)
        local thumb_y = y + (scroll / max_scroll) * (h - thumb_h)
        d.rect(x - 1 * s, thumb_y, line_w + 2 * s, thumb_h, with_alpha(INK_TEXT, 0.88), s)
    end
end

local function draw_keycap(d, x, y, key, h, s, dark)
    local kh = h or (28 * s)
    local fpx = math.max(12, kh * 0.71)
    local tw = d.font_measure("sans", key, fpx)
    local kw = math.max(kh, tw + 11 * s)
    local bg = dark and { 0.14, 0.15, 0.18, 0.90 } or WHITE
    local fg = dark and INK_TEXT or INK_DARK
    d.rect(x, y, kw, kh, bg, 2 * s)
    if dark then
        d.outline(x, y, kw, kh, with_alpha(INK_TEXT, 0.35), 2 * s, 1.0)
    end
    d.font_text("sans", x + kw * 0.5, y + (kh - fpx) * 0.42, key, fpx, fg, 1)
    return kw
end

local function draw_pad_badge(d, x, y, label, h, s)
    local r = h * 0.48
    local cx = x + r
    local cy = y + h * 0.5
    if label == "LB" or label == "RB" or label == "LT" or label == "RT" then
        local w = h * 1.32
        d.rect(x, y + h * 0.1, w, h * 0.80, WHITE, 5 * s)
        d.font_text("sans", x + w * 0.5, cy - h * 0.32, label, h * 0.60, INK_DARK, 1)
        return w
    end
    d.circle(cx, cy, r, WHITE, 0)
    if label == "L" or label == "R" then
        d.circle(cx, cy, r * 0.78, INK_DARK, math.max(1, s * 1.5))
    end
    if label == "≡" then
        for i = -1, 1 do
            d.line(cx - r * 0.48, cy + i * 4 * s, cx + r * 0.48, cy + i * 4 * s, INK_DARK, math.max(1, 2 * s))
        end
        return r * 2
    end
    local fpx = math.max(11, h * 0.67)
    d.font_text("sans", cx, cy - fpx * 0.54, label, fpx, INK_DARK, 1)
    return r * 2
end

local function draw_brush_row_3slice(d, x, y, w, h, s)
    local tail = 38 * s
    local ok = d.image_3slice("assets/brush_row.png", x, y, w + tail, h, 64, 256, WHITE)
    if not ok then
        -- Same 64 / 1728 / 256 source regions for packs using separate textures.
        local unit = math.min(h / 160, (w + tail) / 320)
        local left, right = 64 * unit, 256 * unit
        local mid = w + tail - left - right
        if d.image("assets/brush_row_m.png", x + left, y, mid, h, WHITE) then
            d.image("assets/brush_row_l.png", x, y, left, h, WHITE)
            d.image("assets/brush_row_r.png", x + left + mid, y, right, h, WHITE)
        else
            d.rect(x, y, w, h, { 0.86, 0.84, 0.80, 0.96 }, 3 * s)
        end
    end
end

local function draw_diamond(d, cx, cy, r, col)
    d.triangle(cx, cy - r, cx + r * 0.68, cy, cx - r * 0.68, cy, col)
    d.triangle(cx - r * 0.68, cy, cx + r * 0.68, cy, cx, cy + r, col)
end

local function draw_star(d, x, y, r)
    local b = r * 0.28
    d.triangle(x, y - r, x + b, y, x - b, y, WHITE)
    d.triangle(x, y + r, x - b, y, x + b, y, WHITE)
    d.triangle(x - r * 0.83, y, x, y - b, x, y + b, WHITE)
    d.triangle(x + r * 0.83, y, x, y + b, x, y - b, WHITE)
end

local function fit_line(d, font, text, size, width)
    if not text or text == "" then return "" end
    if d.font_measure(font, text, size) <= width then return text end
    local lo, hi = 0, utf8.len(text) or #text
    while lo < hi do
        local mid = math.ceil((lo + hi) / 2)
        local off = utf8.offset(text, mid + 1)
        local prefix = off and string.sub(text, 1, off - 1) or text
        if d.font_measure(font, prefix .. "...", size) <= width then
            lo = mid
        else
            hi = mid - 1
        end
    end
    local off = utf8.offset(text, lo + 1)
    return (off and string.sub(text, 1, off - 1) or "") .. "..."
end

-- Track Latin display titles without splitting composed or shaped text.
local function draw_heading(d, L, y, label, px)
    local x, width = L.right_x, L.right_w
    local text = fit_line(d, "serif", label, px, width)
    if #text < 2 or text:find("[^ -~]") then
        d.font_text("serif", x, y, text, px, INK_TEXT, 0)
        return
    end
    local advances, total = {}, 0
    for i = 1, #text do
        advances[i] = d.font_measure("serif", text:sub(i, i), px)
        total += advances[i]
    end
    local gap = math.min(px * 0.055, (width - total) / (#text - 1))
    if gap <= 0 then
        d.font_text("serif", x, y, text, px, INK_TEXT, 0)
        return
    end
    for i = 1, #text do
        d.font_text("serif", x, y, text:sub(i, i), px, INK_TEXT, 0)
        x += advances[i] + gap
    end
end

local function wrap_lines(d, font, text, px, width)
    local lines = {}
    if not text or text == "" then return lines end
    local normalized = text:gsub("\r\n", "\n"):gsub("\r", "\n")
    for paragraph in (normalized .. "\n"):gmatch("([^\n]*)\n") do
        local line = ""
        for word in paragraph:gmatch("%S+") do
            local candidate = line == "" and word or line .. " " .. word
            if d.font_measure(font, candidate, px) <= width then
                line = candidate
            else
                if line ~= "" then table.insert(lines, line) end
                line = word
                if d.font_measure(font, word, px) > width then
                    line = ""
                    for _, code in utf8.codes(word) do
                        local char = utf8.char(code)
                        if line ~= "" and d.font_measure(font, line .. char, px) > width then
                            table.insert(lines, line)
                            line = ""
                        end
                        line = line .. char
                    end
                end
            end
        end
        table.insert(lines, line)
    end
    return lines
end

local function has_rich_runs(paragraphs)
    for _, paragraph in ipairs(paragraphs or {}) do
        for _, run in ipairs(paragraph) do
            if run.kind == "keycap" or run.kind == "icon" then return true end
        end
    end
    return false
end

local function layout_help_runs(d, paragraphs, body_px, width, s)
    local body, rich = {}, {}
    local function measure(text) return d.font_measure("sans", text, body_px) end
    local space = measure(" ")
    local line, plain, x, gap = {}, "", 0, false
    local function finish()
        table.insert(body, plain)
        table.insert(rich, line)
        line, plain, x, gap = {}, "", 0, false
    end
    local function place(kind, text, w, icon_id)
        if x > 0 and x + (gap and space or 0) + w > width then finish() end
        local prefix = gap and x > 0 and " " or ""
        local last = line[#line]
        if kind == "text" and last and last.kind == "text" then
            local joined = last.text .. prefix .. text
            local end_x = last.x + measure(joined)
            if end_x <= width then
                last.text, x = joined, end_x
                plain, gap = plain .. prefix .. text, false
                return
            end
            finish()
            prefix = ""
        end
        if prefix ~= "" then x = x + space end
        table.insert(line, { kind = kind, x = x, text = text, icon_id = icon_id })
        plain, x, gap = plain .. prefix .. text, x + w, false
    end
    local function words(text)
        for token in text:gmatch("%s*%S+") do
            local word = token:match("%S+")
            gap = gap or #token > #word
            local w = measure(word)
            if w > width then
                if #line > 0 then finish() end
                for _, code in utf8.codes(word) do
                    local char = utf8.char(code)
                    place("text", char, measure(char))
                end
            else
                place("text", word, w)
            end
        end
        if text:match("%s$") then gap = true end
    end
    for _, paragraph in ipairs(paragraphs) do
        for _, run in ipairs(paragraph) do
            local text = run.label or run.text or "?"
            if run.kind == "text" then
                words(text)
            else
                local kh = 28 * s
                local w = run.kind == "keycap"
                    and math.max(kh, d.font_measure("sans", text, math.max(12, kh * 0.71)) + 11 * s)
                    or math.max(23 * s, measure(text))
                if w <= width then
                    place(run.kind, text, w, run.icon_id)
                else
                    words(text)
                end
            end
        end
        finish()
    end
    return body, rich
end

local function draw_help_line(d, runs, left, y, step, px, s)
    for _, run in ipairs(runs) do
        local x = left + run.x
        if run.kind == "keycap" then
            local h = 28 * s
            draw_keycap(d, x, y + (step - h) * 0.5, run.text, h, s, false)
        else
            local size = 23 * s
            local drawn = run.kind == "icon" and run.icon_id
                and d.icon(run.icon_id, x, y + (step - size) * 0.5, size, size, INK_TEXT)
            if not drawn then
                d.font_text("sans", x, y, run.text, px, INK_TEXT, 0)
            end
        end
    end
end

local function draw_wrapped(d, alias, x, y, max_w, text, px, col, line_h)
    if not text or text == "" then return y end
    local cy = y
    local s = line_h / 28.0
    local first_para = true
    for para in string.gmatch(text .. "\n", "([^\n]*)\n") do
        if not first_para then cy = cy + 6 * s end
        first_para = false
        local cur = ""
        for word in string.gmatch(para, "%S+") do
            local cand = (cur == "") and word or (cur .. " " .. word)
            if d.font_measure(alias, cand, px) > max_w and cur ~= "" then
                d.font_text(alias, x, cy, cur, px, col, 0)
                cy = cy + line_h
                cur = word
            else
                cur = cand
            end
        end
        if cur ~= "" then
            d.font_text(alias, x, cy, cur, px, col, 0)
            cy = cy + line_h
        end
    end
    return cy
end

local function draw_option_pips(d, cx, y, count, active_idx, s)
    if not count or count <= 1 or count > 10 then return end
    local pw = 16 * s
    local gap = 6 * s
    local total = count * pw + (count - 1) * gap
    local sx = cx - total * 0.5
    for i = 1, count do
        local col = i == active_idx and INK_DARK or with_alpha(INK_DARK, 0.30)
        d.rect(sx + (i - 1) * (pw + gap), y, pw, 2.5 * s, col, 1)
    end
end

local function draw_chevron(d, cx, cy, dir, sz, col)
    local thick = math.max(1.8, sz * 0.22)
    if dir < 0 then
        d.line(cx + sz * 0.45, cy - sz * 0.65, cx - sz * 0.35, cy, col, thick)
        d.line(cx - sz * 0.35, cy, cx + sz * 0.45, cy + sz * 0.65, col, thick)
    else
        d.line(cx - sz * 0.45, cy - sz * 0.65, cx + sz * 0.35, cy, col, thick)
        d.line(cx + sz * 0.35, cy, cx - sz * 0.45, cy + sz * 0.65, col, thick)
    end
end

local function draw_row(d, x, y, w, h, s, selected, hovered)
    if selected then
        draw_brush_row_3slice(d, x, y, w, h, s)
    else
        if hovered then d.rect(x, y, w, h, with_alpha(WHITE, 0.055), 0) end
        d.line(x, y + h, x + w, y + h, HAIRLINE, 1)
    end
end

local function draw_section_header(d, L, title, y)
    d.font_text("sans", L.list_x + 12 * L.s, y + 6 * L.s, title, 24 * L.s, INK_HEADER, 0)
    d.line(L.list_x, y + L.sec_hdr_h - 4 * L.s, L.list_x + L.list_w, y + L.sec_hdr_h - 4 * L.s, HAIRLINE, 1.0)
end

local function draw_pill_btn(d, p, x, y, w, h, label, s, enabled, primary)
    local hov = enabled ~= false and point_in_rect(p.x, p.y, x, y, w, h)
    local bg = hov and with_alpha(INK_TEXT, 0.92)
        or (primary and with_alpha(INK_VERMILION, 0.30) or with_alpha(WHITE, 0.10))
    local border = hov and with_alpha(INK_TEXT, 0.95)
        or (primary and with_alpha(INK_VERMILION, 0.85) or with_alpha(INK_TEXT, 0.30))
    local fg = (enabled == false) and with_alpha(INK_MUTED, 0.55)
        or (hov and INK_DARK or INK_TEXT)
    d.rect(x, y, w, h, bg, 4 * s)
    d.outline(x, y, w, h, border, 4 * s, 1.0)
    d.font_text("sans", x + w * 0.5, y + (h - 19 * s) * 0.45, fit_line(d, "sans", label, 19 * s, w - 12 * s), 19 * s, fg, 1)
    return hov and p.left_pressed
end

local function draw_legend_items(d, p, L, items)
    local rx = L.ux + L.uw - 48 * L.s
    local ly = L.legend_y
    for i = #items, 1, -1 do
        local it = items[i]
        if it.key then
            local fpx = 21 * L.s
            local lw = d.font_measure("sans", it.label, fpx)
            local kw = math.max(28 * L.s, d.font_measure("sans", it.key, math.max(12, 20 * L.s)) + 11 * L.s)
            local total = kw + 10 * L.s + lw
            local sx = rx - total
            draw_keycap(d, sx, ly, it.key, 28 * L.s, L.s, false)
            d.font_text("sans", sx + kw + 10 * L.s, ly + 4 * L.s, it.label, fpx, it.enabled == false and INK_HEADER or INK_TEXT, 0)
            if it.enabled ~= false and it.on_click and p.left_pressed and point_in_rect(p.x, p.y, sx - 4 * L.s, ly - 6 * L.s, total + 8 * L.s, 40 * L.s) then
                it.on_click()
            end
            rx = sx - 28 * L.s
        else
            local bw = (it.width or 126) * L.s
            local sx = rx - bw
            if draw_pill_btn(d, p, sx, ly - 2 * L.s, bw, 32 * L.s, it.label, L.s, it.enabled ~= false, it.primary) then
                if it.on_click then it.on_click() end
            end
            rx = sx - 20 * L.s
        end
    end
end

local function row_focus(sections, x, y, w, h, scroll, header, row, gap, px, py, remembered, dragging, line_h, pressed)
    local cy = y - scroll
    local first, partial, preview, previous, hovered, dragged
    local inside = point_in_rect(px, py, x, y, w, h)
    for _, sec in ipairs(sections) do
        if sec.title and sec.title ~= "" then cy = cy + header end
        if sec.lines then cy = cy + #sec.lines * line_h end
        for _, item in ipairs(sec.items or {}) do
            if cy + row > y and cy < y + h then
                if inside and py >= cy and py < cy + row then hovered = item end
                if not item.disabled and item.kind ~= "unknown" then
                    if item.kind == "preview" then
                        preview = preview or item
                    elseif cy >= y and cy + row <= y + h then
                        first = first or item
                    else
                        partial = partial or item
                    end
                    if item.id and item.id == remembered then previous = item end
                    if item.id and item.id == dragging then dragged = item end
                end
            end
            cy = cy + row
        end
        cy = cy + gap
    end
    local hit = pressed and hovered and not hovered.disabled and hovered.kind ~= "unknown" and hovered
    return dragged or hit or previous or first or partial or preview, hovered
end

--------------------------------------------------------------------------------
-- 0. SEAMLESS TRANSITION CURTAIN (`on_render_transition`)
--------------------------------------------------------------------------------

function on_render_transition(ctx)
    draw_backdrop(viui.draw, ctx)
    return true
end

--------------------------------------------------------------------------------
-- 1. ESC PAUSE MENU (`on_render_pause`) — includes instant 0 ms GAME tab!
--------------------------------------------------------------------------------

local NAV_TABS = {
    { id = "command",  label = "COMMAND",  desc = "Navigate menus, toggle UI overrides, or switch hot-reloadable Luau theme packs." },
    { id = "map",      label = "MAP",      desc = "Open the full world map and place navigation waypoints." },
    { id = "game",     label = "GAME",     desc = "Save, load, start a new playthrough, or run live mission controls." },
    { id = "help",     label = "HELP",     desc = "Browse gameplay guides, brief history, and tutorials." },
    { id = "photo",    label = "PHOTO",    desc = "Enter photo mode to frame and capture cinematic shots." },
    { id = "settings", label = "SETTINGS", desc = "Configure controls, display, camera, audio, and accessibility." },
    { id = "pengvin",  label = "MODS",     desc = "Manage runtime mod settings and diagnostics." },
    { id = "exit",     label = "EXIT",     desc = "Return to the title screen or exit to desktop." },
}

local function build_command_sections(ctx, p)
    local mission = { title = "Mission", items = {}, lines = {} }
    local activity = p.activity or { active = false, chapter = "", title = "", actions = {} }
    if activity.active then
        if activity.chapter ~= "" then
            table.insert(mission.lines, { text = activity.chapter, font = "sans", size = 20, color = INK_MUTED })
        end
        if activity.title ~= "" then
            table.insert(mission.lines, { text = activity.title, font = "serif", size = 26, color = INK_TEXT })
        end
        for _, action in ipairs(activity.actions or {}) do
            table.insert(mission.items, {
                label = action.label,
                val = action.is_danger and "EXIT" or "ACTION",
                desc = "Execute live mission control directly through the engine pause flow.",
                mission = true,
                danger = action.is_danger,
                disabled = not action.actionable or action.index == nil,
                act = function()
                    if action.actionable and action.index ~= nil then
                        viui.actions.pause_row(action.index)
                    end
                end,
            })
        end
    else
        table.insert(mission.lines, { text = "No active activity", font = "sans", size = 21, color = INK_MUTED })
    end

    local pack_idx = 1
    if p.packs then
        for i, pk in ipairs(p.packs) do
            if pk.id == p.active_pack_id then pack_idx = i break end
        end
    end

    return {
        mission,
        {
            title = "Game & Modules",
            items = {
                { label = "Resume Game", val = "ESC", desc = "Close the pause menu and return to gameplay immediately.", act = function() viui.actions.pause_resume() end },
                { label = "Vehicle Controls", val = "Panel", desc = "Toggle engine, lights, hazards, door locks, roof, hood, and trunk.", act = function() viui.actions.toggle_vehicle() end },
                { label = "Radio Interface", val = (ctx.radio and ctx.radio.radio_on) and "On" or "Off", desc = "Browse live radio stations, adjust volume, and control track playback.", act = function() viui.actions.toggle_radio() end },
                { label = "Weapon Hotbar", val = "Toggle", desc = "Open or close the horizontal PC weapon hotbar overlay.", act = function() viui.actions.toggle_weapons() end },
                { label = "HUD Layout Editor", val = "F8", desc = "Drag, resize, and toggle visibility for every independent HUD widget.", act = function() viui.actions.open_editor() end },
            },
        },
        {
            title = "UI Overrides & Pack",
            items = {
                { label = "Custom ESC Menu", val = p.replace_stock and "On" or "Off", desc = "Replace the stock pause page with VIUI's GPU-rendered menu.", stepper = true, act = function() viui.actions.toggle_replace_esc() end },
                { label = "Custom Settings Menu", val = p.custom_settings and "On" or "Off", desc = "Bind Settings directly to the live engine ViewModel with a 1-click Stock fallback.", stepper = true, act = function() viui.actions.toggle_custom_settings() end },
                { label = "Custom Weapon Wheel", val = p.replace_wheel and "On" or "Off", desc = "Render the custom radial or Luau cross selector over the live engine wheel.", stepper = true, act = function() viui.actions.toggle_replace_wheel() end },
                { label = "Modular HUD Mode", val = p.hud_mode or "Dynamic", desc = "Cycle between Dynamic, Always On, and Off for custom HUD widgets.", stepper = true, act = function() viui.actions.cycle_modular_hud() end },
                {
                    label = "Active Theme Pack", val = p.active_pack_name or p.active_pack_id or "Default",
                    desc = "Click left/right arrows to switch between all installed theme & Luau packs live.",
                    pack_stepper = true,
                    act_prev = function()
                        if p.packs and #p.packs > 0 then
                            local prev = ((pack_idx - 2) % #p.packs) + 1
                            viui.actions.select_pack(p.packs[prev].id)
                        end
                    end,
                    act_next = function() viui.actions.next_pack() end,
                },
            },
        },
    }, mission
end

local function build_game_sections(p)
    local ga = p.game_available or { save = true, load = true, new = true }
    local game_sec = {
        title = "Game",
        items = {
            {
                label = "Save Game", val = ga.save and "SAVE" or "LOCKED",
                desc = "Save your current progress to an available slot.",
                disabled = not ga.save,
                act = function() viui.actions.pause_nav("save") end,
            },
            {
                label = "Load Game", val = ga.load and "LOAD" or "LOCKED",
                desc = "Load a previously saved playthrough.",
                disabled = not ga.load,
                act = function() viui.actions.pause_nav("load") end,
            },
            {
                label = "New Game", val = ga.new and "START" or "LOCKED",
                desc = "Begin a fresh story playthrough from the opening.",
                danger = true,
                disabled = not ga.new,
                act = function() viui.actions.pause_nav("new") end,
            },
        },
    }

    local mission = { title = "Mission", items = {}, lines = {} }
    local activity = p.activity or { active = false, chapter = "", title = "", actions = {} }
    local seen = {}
    if activity.active then
        if activity.chapter ~= "" then
            table.insert(mission.lines, { text = activity.chapter, font = "sans", size = 20, color = INK_MUTED })
        end
        if activity.title ~= "" then
            table.insert(mission.lines, { text = activity.title, font = "serif", size = 26, color = INK_TEXT })
        end
        for _, action in ipairs(activity.actions or {}) do
            if action.index ~= nil then seen[action.index] = true end
            table.insert(mission.items, {
                label = action.label,
                val = action.is_danger and "EXIT" or "ACTION",
                desc = "Execute live mission control directly through the engine pause flow.",
                mission = true,
                danger = action.is_danger,
                disabled = not action.actionable or action.index == nil,
                act = function()
                    if action.actionable and action.index ~= nil then
                        viui.actions.pause_row(action.index)
                    end
                end,
            })
        end
    else
        table.insert(mission.lines, { text = "No active activity", font = "sans", size = 21, color = INK_MUTED })
    end
    for _, mr in ipairs(p.mission_rows or {}) do
        if not seen[mr.index] then
            table.insert(mission.items, {
                label = mr.label,
                val = mr.is_danger and "EXIT" or "ACTION",
                desc = "Execute live mission control directly through the engine pause flow.",
                mission = true,
                danger = mr.is_danger,
                disabled = false,
                act = function() viui.actions.pause_row(mr.index) end,
            })
        end
    end

    return { game_sec, mission }, mission
end

function on_render_pause(ctx)
    local p = ctx.pause
    if not p then return false end
    ensure_fonts()

    -- Reset local tab selection if Pause was closed and reopened.
    local elapsed = (ctx.time and ctx.time.elapsed) or 0
    if elapsed < last_pause_t or (elapsed - last_pause_t) > 0.35 then
        pause_tab = "command"
        pause_scroll_by_tab.command = 0.0
        pause_scroll_by_tab.game = 0.0
    end
    last_pause_t = elapsed

    local d = viui.draw
    local L = ink_layout(ctx)
    local s, px, py, click = L.s, ctx.pointer.x, ctx.pointer.y, ctx.pointer.left_pressed

    draw_backdrop(d, ctx)

    -- Top navigation bar flanked by [Q] / [E] keycaps.
    local step = L.nav_w / #NAV_TABS
    draw_keycap(d, L.nav_x - 52 * s, L.nav_y + 9 * s, "Q", 28 * s, s, false)
    draw_keycap(d, L.nav_x + L.nav_w + 24 * s, L.nav_y + 9 * s, "E", 28 * s, s, false)

    local tab_index = math.floor((px - L.nav_x) / step) + 1
    local over_nav = py >= L.nav_y and py < L.nav_y + L.nav_h and NAV_TABS[tab_index]
    local preview_tab = over_nav or (pause_tab == "game" and NAV_TABS[3] or NAV_TABS[1])
    local hovered_title = preview_tab.id == "command" and "COMMAND HUB" or preview_tab.label
    local hovered_desc = preview_tab.desc
    if click and over_nav then
        if over_nav.id == "command" or over_nav.id == "game" then
            pause_tab = over_nav.id
            pause_scroll_by_tab[over_nav.id] = 0.0
        else
            viui.actions.pause_nav(over_nav.id)
        end
    end
    for i, tab in ipairs(NAV_TABS) do
        local tx = L.nav_x + (i - 1) * step
        local is_active = (tab.id == pause_tab)
        if is_active then
            d.image("assets/brush_tab.png", tx - 6 * s, L.nav_y - 4 * s, step + 12 * s, L.nav_h + 8 * s, WHITE)
        elseif over_nav == tab then
            d.rect(tx + 2 * s, L.nav_y + 2 * s, step - 4 * s, L.nav_h - 4 * s, with_alpha(WHITE, 0.10), 3 * s)
        end
        d.font_text("sans", tx + step * 0.5, L.nav_y + 9 * s, tab.label, 26 * s, is_active and INK_DARK or with_alpha(INK_TEXT, 0.82), 1)
    end
    draw_hrule(d, L.rule_x, L.rule_y, L.rule_w, 0.42)

    if ctx.hud and ctx.hud.ready then
        local cash = fmt_dollars(ctx.hud.cash)
        local wallet_x = L.ux + L.uw - 34 * s
        local size = 25 * s
        local available = wallet_x - (L.nav_x + L.nav_w + 108 * s)
        size *= math.min(1, available / math.max(1, d.font_measure("sans", cash, size)))
        local dx = wallet_x - d.font_measure("sans", cash, size) - 24 * s
        draw_star(d, dx, L.nav_y + 23 * s, 14 * s)
        draw_star(d, dx + 10 * s, L.nav_y + 14 * s, 5 * s)
        draw_star(d, dx + 10 * s, L.nav_y + 32 * s, 4 * s)
        d.font_text("sans", wallet_x, L.nav_y + (L.nav_h - size) * 0.5, cash, size, INK_TEXT, 2)
    end

    local sections, mission
    if pause_tab == "game" then
        sections, mission = build_game_sections(p)
    else
        sections, mission = build_command_sections(ctx, p)
    end

    local mission_line_h = 38 * s
    local total_h = math.max(0, #sections - 1) * L.sec_gap
    for _, sec in ipairs(sections) do
        total_h = total_h + L.sec_hdr_h + #(sec.lines or {}) * mission_line_h + #sec.items * L.row_h
    end
    local max_scroll = math.max(0, total_h - L.list_h)
    local cur_scroll = pause_scroll_by_tab[pause_tab] or 0.0
    if ctx.pointer.wheel ~= 0 and point_in_rect(px, py, L.list_x - 20 * s, L.list_y, L.list_w + 60 * s, L.list_h) then
        cur_scroll = clamp(cur_scroll - norm_wheel(ctx.pointer.wheel) * L.row_h, 0, max_scroll)
    end
    cur_scroll = clamp(cur_scroll, 0, max_scroll)
    pause_scroll_by_tab[pause_tab] = cur_scroll

    draw_scrollbar_divider(d, L.div_x, L.list_y, L.list_h, cur_scroll, max_scroll, L.list_h, total_h, s)

    d.push_clip(L.list_x - 8 * s, L.list_y - 4 * s, L.list_w + 56 * s, L.list_h + 8 * s)
    local focused, hovered = row_focus(sections, L.list_x, L.list_y, L.list_w, L.list_h, cur_scroll,
        L.sec_hdr_h, L.row_h, L.sec_gap, px, py, nil, nil, mission_line_h, click)
    local cy = L.list_y - cur_scroll
    for _, sec in ipairs(sections) do
        draw_section_header(d, L, sec.title, cy)
        cy = cy + L.sec_hdr_h
        if sec == mission then
            for _, line in ipairs(mission.lines or {}) do
                local size = line.size * s
                local fitted = fit_line(d, line.font, line.text, size, L.list_w - 44 * s)
                d.font_text(line.font, L.list_x + 22 * s, cy + (mission_line_h - size) * 0.45, fitted, size, line.color, 0)
                cy = cy + mission_line_h
            end
        end

        for _, item in ipairs(sec.items) do
            local vis = (cy + L.row_h >= L.list_y - 10 * s) and (cy <= L.list_y + L.list_h + 10 * s)
            if vis then
                local selected = focused == item
                draw_row(d, L.list_x, cy, L.list_w, L.row_h, s, selected, hovered == item)
                if selected and not item.disabled then
                    hovered_title = string.upper(item.label)
                    hovered_desc = item.desc
                end
                if hovered == item and not item.disabled then
                    if click then
                        if item.pack_stepper then
                            if px < L.list_x + L.list_w * 0.74 then
                                item.act_prev()
                            else
                                item.act_next()
                            end
                        elseif item.act then
                            item.act()
                        end
                    end
                end

                local lx = L.list_x + 22 * s
                if item.mission then
                    local seal = item.disabled and with_alpha(WHITE, 0.38) or WHITE
                    d.image("assets/ink_seal.png", lx, cy + (L.row_h - 26 * s) * 0.5, 26 * s, 26 * s, seal)
                    lx = lx + 34 * s
                end
                local label_col = selected and INK_DARK or (item.danger and { 0.90, 0.44, 0.42, 1.0 } or INK_TEXT)
                if item.disabled then label_col = with_alpha(label_col, 0.40) end
                local label = item.mission and fit_line(d, "sans", item.label, 27 * s, L.list_w * 0.60 - 56 * s) or item.label
                d.font_text("sans", lx, cy + (L.row_h - 27 * s) * 0.45, label, 27 * s, label_col, 0)

                local val_cx = L.list_x + L.list_w * 0.74
                local val_col = item.disabled and with_alpha(INK_TEXT, 0.40) or (selected and INK_DARK or INK_TEXT)
                if selected and (item.stepper or item.pack_stepper) then
                    draw_chevron(d, L.list_x + L.list_w * 0.55, cy + L.row_h * 0.5, -1, 14 * s, INK_DARK)
                    draw_chevron(d, L.list_x + L.list_w * 0.93, cy + L.row_h * 0.5, 1, 14 * s, INK_DARK)
                end
                local value = fit_line(d, "sans", item.val or "", 26 * s, L.list_w * 0.33)
                d.font_text("sans", val_cx, cy + (L.row_h - 26 * s) * 0.45, value, 26 * s, val_col, 1)
            end
            cy = cy + L.row_h
        end
        cy = cy + L.sec_gap
    end
    d.pop_clip()

    -- Right atmospheric focal panel: emblem + title + description + session dossier.
    local emb_w, emb_h = 268 * s, 310 * s
    d.image("assets/ink_emblem.png", L.right_x + (L.right_w - emb_w) * 0.5, L.list_y - 18 * s, emb_w, emb_h, WHITE)

    local title_y = L.list_y + 298 * s
    draw_heading(d, L, title_y, hovered_title, 44 * s)
    draw_hrule(d, L.right_x, title_y + 60 * s, L.right_w, 0.40)
    local after_desc = draw_wrapped(d, "sans", L.right_x, title_y + 82 * s, L.right_w, hovered_desc, 24 * s, INK_MUTED, 32 * s)

    local dos_y = math.max(title_y + 176 * s, after_desc + 30 * s)
    d.image("assets/ink_seal.png", L.right_x, dos_y, 36 * s, 36 * s, WHITE)
    d.font_text("sans", L.right_x + 50 * s, dos_y + 5 * s, "SESSION DOSSIER", 23 * s, INK_HEADER, 0)
    d.line(L.right_x, dos_y + 46 * s, L.right_x + L.right_w, dos_y + 46 * s, HAIRLINE, 1.0)

    local stats = {}
    if ctx.hud and ctx.hud.ready then
        stats[#stats + 1] = { "HEALTH", tostring(ctx.hud.health) .. " / " .. tostring(ctx.hud.max_health) }
        stats[#stats + 1] = { "WALLET", fmt_dollars(ctx.hud.cash) }
        stats[#stats + 1] = { "BANK", fmt_dollars(ctx.hud.bank) }
        stats[#stats + 1] = { "WEAPON", ctx.hud.active_weapon or "Unarmed" }
    end
    if ctx.radio then
        stats[#stats + 1] = { "RADIO", ctx.radio.radio_on and (ctx.radio.now_playing ~= "" and ctx.radio.now_playing or "On") or "Off" }
    end
    if ctx.vehicle then
        stats[#stats + 1] = { "VEHICLE", ctx.vehicle.in_vehicle and (ctx.vehicle.engine_running and "Running" or "Parked") or "On Foot" }
    end
    stats[#stats + 1] = { "PACK", p.active_pack_name or p.active_pack_id or "default" }

    local sy = dos_y + 62 * s
    for _, row in ipairs(stats) do
        d.font_text("sans", L.right_x, sy, row[1], 22 * s, INK_HEADER, 0)
        d.font_text("sans", L.right_x + L.right_w, sy, fit_line(d, "sans", row[2], 23 * s, L.right_w * 0.76), 23 * s, INK_TEXT, 2)
        sy = sy + 38 * s
    end

    draw_legend_items(d, ctx.pointer, L, {
        { key = "F8", label = "Layout Editor", on_click = function() viui.actions.open_editor() end },
        { key = "R", label = "Next Pack", on_click = function() viui.actions.next_pack() end },
        { key = "Esc", label = "Resume", on_click = function()
            viui.actions.pause_resume()
        end },
    })
    return true
end

--------------------------------------------------------------------------------
-- 2. NATIVE GAME SUBDRAWER FALLBACK (`on_render_game`) — unified shell
--------------------------------------------------------------------------------

local game_drawer_scroll = 0

function on_render_game(ctx)
    local rows = {}
    for _, row in ipairs(ctx.pause.rows or {}) do
        if row.kind == "game" or row.kind == "mission" then
            table.insert(rows, row)
        end
    end
    local count = #rows
    ensure_fonts()
    local d = viui.draw
    local L = ink_layout(ctx)
    local s, p = L.s, ctx.pointer

    draw_backdrop(d, ctx)
    if count == 0 then return true end
    local step = L.nav_w / #NAV_TABS
    for i, tab in ipairs(NAV_TABS) do
        local tx = L.nav_x + (i - 1) * step
        local is_active = tab.id == "game"
        if is_active then
            d.image("assets/brush_tab.png", tx - 6 * s, L.nav_y - 4 * s, step + 12 * s, L.nav_h + 8 * s, WHITE)
        end
        d.font_text("sans", tx + step * 0.5, L.nav_y + 9 * s, tab.label, 26 * s, is_active and INK_DARK or with_alpha(INK_TEXT, 0.82), 1)
    end
    draw_hrule(d, L.rule_x, L.rule_y, L.rule_w, 0.42)

    local total_h = L.sec_hdr_h + count * L.row_h
    local max_scroll = math.max(0, total_h - L.list_h)
    local inside = point_in_rect(p.x, p.y, L.list_x, L.list_y, L.list_w, L.list_h)
    if p.wheel ~= 0 and inside then
        game_drawer_scroll = clamp(game_drawer_scroll - norm_wheel(p.wheel) * L.row_h, 0, max_scroll)
    end
    game_drawer_scroll = clamp(game_drawer_scroll, 0, max_scroll)
    draw_scrollbar_divider(d, L.div_x, L.list_y, L.list_h, game_drawer_scroll, max_scroll, L.list_h, total_h, s)

    d.push_clip(L.list_x - 8 * s, L.list_y - 4 * s, L.list_w + 56 * s, L.list_h + 8 * s)
    local cy = L.list_y - game_drawer_scroll
    local selected
    for i, row in ipairs(rows) do
        local top = cy + L.sec_hdr_h + (i - 1) * L.row_h
        if row.actionable and top >= L.list_y and top + L.row_h <= L.list_y + L.list_h then
            selected = row
            break
        end
    end
    draw_section_header(d, L, "Game & Activity", cy)
    cy = cy + L.sec_hdr_h
    for _, row in ipairs(rows) do
        local hovered = inside and row.actionable and p.y >= cy and p.y < cy + L.row_h
        draw_row(d, L.list_x, cy, L.list_w, L.row_h, s, row == selected, hovered)
        if hovered and p.left_pressed then
            viui.actions.pause_row(row.index)
        end
        local col = row == selected and INK_DARK or (row.actionable and (row.is_danger and { 0.90, 0.44, 0.42, 1.0 } or INK_TEXT) or with_alpha(INK_TEXT, 0.40))
        local label = row.label ~= "" and row.label or row.action or ""
        d.font_text("sans", L.list_x + 22 * s, cy + (L.row_h - 27 * s) * 0.45, fit_line(d, "sans", label, 27 * s, L.list_w - 44 * s), 27 * s, col, 0)
        cy = cy + L.row_h
    end
    d.pop_clip()

    local emb_w, emb_h = 268 * s, 310 * s
    d.image("assets/ink_emblem.png", L.right_x + (L.right_w - emb_w) * 0.5, L.list_y - 18 * s, emb_w, emb_h, WHITE)
    draw_heading(d, L, L.list_y + 298 * s, "GAME", 44 * s)
    draw_hrule(d, L.right_x, L.list_y + 352 * s, L.right_w, 0.40)
    draw_wrapped(d, "sans", L.right_x, L.list_y + 368 * s, L.right_w, "Save, load, start a new playthrough, or execute active mission controls.", 21 * s, INK_MUTED, 28 * s)

    draw_legend_items(d, p, L, {
        { key = "Esc", label = "Back" },
    })
    return true, { L.list_x, L.list_y, L.list_w, L.list_h }
end

--------------------------------------------------------------------------------
-- 3. SETTINGS & PENGVIN MODS (`on_render_settings`, `on_render_pengvin`)
--------------------------------------------------------------------------------

local CAT_ICONS = {
    "assets/cat_controls.png",
    "assets/cat_controller.png",
    "assets/cat_gameplay.png",
    "assets/cat_display.png",
    "assets/cat_ui.png",
    "assets/cat_camera.png",
    "assets/cat_audio.png",
    "assets/cat_access.png",
}

local CONTROL_MAPS = {
    ["On Foot"] = {
        { "Move",        { "W", "A", "S", "D" }, "L" },
        { "Walk",        { "Alt" },              "L" },
        { "Sprint",      { "Shift L" },          "RB" },
        { "Crouch",      { "C" },                "R3" },
        { "Jump / Vault",{ "Space" },            "A" },
        { "Weapon Wheel",{ "Tab" },              "LB" },
        { "Interact",    { "E" },                "X" },
        { "Melee",       { "F" },                "B" },
        { "Reload",      { "R" },                "B" },
        { "Cover",       { "Q" },                "RB" },
        { "Look",        { "mouse:move" },       "R" },
        { "Pause Menu",  { "Esc" },              "≡" },
    },
    ["Aiming"] = {
        { "Aim",         { "mouse:rmb" },        "LT" },
        { "Fire",        { "mouse:lmb" },        "RT" },
        { "Cycle Weapon",{ "mouse:scroll" },     "LB" },
        { "Reload",      { "R" },                "X" },
        { "Focus / Zoom",{ "Shift L" },          "RS" },
        { "Swap Shoulder",{ "H" },               "L3" },
        { "Switch Target",{ "mouse:move" },      "R" },
    },
    ["Melee"] = {
        { "Light Attack",{ "mouse:lmb" },        "B" },
        { "Heavy Attack",{ "F" },                "X" },
        { "Dodge",       { "Space" },            "A" },
        { "Block",       { "R" },                "X" },
        { "Lock On",     { "mouse:rmb" },        "LT" },
    },
    ["Land / Water Vehicles"] = {
        { "Accelerate",  { "W" },                "RT" },
        { "Brake / Rev", { "S" },                "LT" },
        { "Steer",       { "A", "D" },           "L" },
        { "Handbrake",   { "Space" },            "RB" },
        { "Enter / Exit",{ "F" },                "Y" },
        { "Headlights",  { "H" },                "→" },
        { "Radio Wheel", { "Q" },                "LB" },
        { "Horn",        { "E" },                "L3" },
        { "Drive-By Aim",{ "mouse:rmb" },        "LB" },
    },
    ["Aircraft"] = {
        { "Throttle Up", { "W" },                "RT" },
        { "Throttle Down",{ "S" },               "LT" },
        { "Pitch / Roll",{ "Numpad" },           "L" },
        { "Yaw Left/Right",{ "A", "D" },         "LB" },
        { "Landing Gear",{ "G" },                "L3" },
        { "Exit Aircraft",{ "F" },               "Y" },
        { "Fire",        { "Space" },            "A" },
    },
    ["Bicycle"] = {
        { "Pedal / Sprint",{ "W", "Shift L" },   "A" },
        { "Brake / Rev", { "S" },                "LT" },
        { "Steer",       { "A", "D" },           "L" },
        { "Bunny Hop",   { "Space" },            "RB" },
        { "Mount / Exit",{ "F" },                "Y" },
    },
    ["Swimming"] = {
        { "Swim",        { "W", "A", "S", "D" }, "L" },
        { "Fast Swim",   { "Shift L" },          "A" },
        { "Dive",        { "Space" },            "RB" },
        { "Surface",     { "C" },                "L" },
        { "Look",        { "mouse:move" },       "R" },
    },
    ["Parachute"] = {
        { "Steer",       { "W", "A", "S", "D" }, "L" },
        { "Brake / Flare",{ "Shift L" },         "LT" },
        { "Deploy Chute",{ "mouse:lmb" },        "A" },
        { "Detach Chute",{ "F" },                "Y" },
    },
}

local function draw_control_map(d, L, state, p)
    local rx, ry, rw, s = L.right_x, L.list_y, L.right_w, L.s
    local rows = CONTROL_MAPS[state.last_ctrl] or CONTROL_MAPS["On Foot"]
    local row_h, key_h = 56 * s, 26 * s
    local label_x = rx + rw * 0.49
    local kb_x = label_x + 20 * s
    local sep_x = rx + rw * 0.80
    local pad_x = sep_x + 26 * s
    local limit = math.max(0, #rows * row_h - L.list_h)
    if state.map ~= rows then state.map, state.map_scroll = rows, 0 end
    local inside = point_in_rect(p.x, p.y, rx, ry, rw, L.list_h)
    state.map_scroll = clamp(state.map_scroll - (inside and norm_wheel(p.wheel) or 0) * row_h, 0, limit)
    local cy = ry - state.map_scroll
    d.push_clip(rx, ry, rw, L.list_h)
    for _, entry in ipairs(rows) do
        local name, keys, pad_btn = entry[1], entry[2], entry[3]
        d.font_text("sans", label_x, cy + (row_h - 25 * s) * 0.45, name .. ":", 25 * s, INK_TEXT, 2)
        local kx, ky = kb_x, cy + (row_h - key_h) * 0.5
        for _, k in ipairs(keys) do
            if string.sub(k, 1, 6) == "mouse:" then
                d.image("assets/glyph_mouse_" .. string.sub(k, 7) .. ".png", kx, ky, key_h, key_h, WHITE)
                kx += key_h + 5 * s
            else
                kx += draw_keycap(d, kx, ky, k, key_h, s, false) + 5 * s
            end
        end
        d.line(sep_x, ky + 2 * s, sep_x, ky + key_h - 2 * s, with_alpha(WHITE, 0.32), 1)
        draw_pad_badge(d, pad_x, ky, pad_btn, key_h, s)
        cy += row_h
    end
    d.pop_clip()
    if limit > 0 then
        local bottom = ry + L.list_h
        if state.map_scroll < limit then
            local fog = { 0.02, 0.026, 0.04, 0.88 }
            local clear = with_alpha(fog, 0)
            d.gradient(rx, bottom - 50 * s, rw, 50 * s, clear, clear, fog, fog)
        end
        d.image("assets/glyph_mouse_scroll.png", rx + rw - 30 * s, bottom - 36 * s, 30 * s, 30 * s, WHITE)
    end
end

local function category_layout(L)
    L.nav_y = 84 * L.s
    L.nav_x = L.list_x + 54 * L.s
    L.list_y = 198 * L.s
    L.list_h = L.sh - L.list_y - 90 * L.s
end

local function category_title(d, L, label, center)
    local s, y = L.s, L.nav_y + L.nav_h + 14 * L.s
    local side = center - L.list_x
    local text = fit_line(d, "sans", label, 26 * s, 2 * side - 20 * s)
    local gap = d.font_measure("sans", text, 26 * s) * 0.5 + 16 * s
    if side > gap then
        draw_hrule(d, L.list_x, y + 14 * s, side - gap, 0.58)
        draw_hrule(d, center + gap, y + 14 * s, side - gap, 0.58)
    end
    d.font_text("sans", center, y, text, 26 * s, INK_TEXT, 1)
    d.line(L.list_x, L.list_y - 7 * s, L.list_x + L.list_w, L.list_y - 7 * s, with_alpha(WHITE, 0.24), 1)
end

local function draw_text_tabs(d, p, L, tabs, active_index, state, on_select)
    local n = #tabs
    if n == 0 then return end
    local s = L.s
    local start_x = L.nav_x
    local avail_w = L.list_w - 108 * s
    local fpx = 24 * s
    local widths, total = {}, 0
    for i, tab in ipairs(tabs) do
        local w = math.min(avail_w * 0.45, math.max(92 * s, d.font_measure("sans", string.upper(tab.label), fpx) + 34 * s))
        widths[i] = w
        total = total + w
    end
    local first = state.first_tab or 1
    if total <= avail_w then
        first = 1
    else
        if active_index ~= state.visible_tab then
            first = active_index
            local used = widths[first]
            while first > 1 and used + widths[first - 1] <= avail_w do
                first -= 1
                used += widths[first]
            end
        end
        if point_in_rect(p.x, p.y, L.nav_x, L.nav_y, avail_w, L.nav_h) and p.wheel ~= 0 then
            first = first - norm_wheel(p.wheel)
        end
        first = clamp(first, 1, n)
    end
    state.first_tab, state.visible_tab = first, active_index

    local z_x = L.nav_x - 54 * s
    local c_x = start_x + math.min(total, avail_w) + 18 * s
    local zw = draw_keycap(d, z_x, L.nav_y + 9 * s, "Q", 28 * s, s, false)
    local cw = draw_keycap(d, c_x, L.nav_y + 9 * s, "E", 28 * s, s, false)
    if p.left_pressed and n > 1 then
        if point_in_rect(p.x, p.y, z_x - 4 * s, L.nav_y, zw + 8 * s, L.nav_h) then
            on_select(tabs[((active_index - 2) % n) + 1])
        elseif point_in_rect(p.x, p.y, c_x - 4 * s, L.nav_y, cw + 8 * s, L.nav_h) then
            on_select(tabs[(active_index % n) + 1])
        end
    end

    category_title(d, L, tabs[active_index].label, (z_x + c_x + cw) * 0.5)
    local tx = start_x
    for i = first, n do
        local tab, tw = tabs[i], widths[i]
        if tx + tw > start_x + avail_w + 1 then break end
        local is_active = (i == active_index)
        local hov = point_in_rect(p.x, p.y, tx, L.nav_y, tw, L.nav_h)
        if is_active then
            d.image("assets/brush_tab.png", tx - 6 * s, L.nav_y - 4 * s, tw + 12 * s, L.nav_h + 8 * s, WHITE)
        elseif hov then
            d.rect(tx + 2 * s, L.nav_y + 2 * s, tw - 4 * s, L.nav_h - 4 * s, with_alpha(WHITE, 0.10), 3 * s)
        end
        d.font_text("sans", tx + tw * 0.5, L.nav_y + 10 * s, fit_line(d, "sans", string.upper(tab.label), fpx, tw - 16 * s), fpx, is_active and INK_DARK or INK_TEXT, 1)
        if p.left_pressed and hov and not is_active then
            on_select(tab)
        end
        tx = tx + tw
    end
end

local function render_settings_page(ctx, state, is_pengvin)
    local s_vm = ctx.settings
    if not s_vm then return false end
    ensure_fonts()

    if state.last_tab ~= s_vm.active_tab then
        state.last_tab = s_vm.active_tab
        state.scroll = 0.0
        state.dragging_id = nil
        state.selected_id = nil
        state.last_ctrl = "On Foot"
        state.map_scroll = 0
    end

    local d = viui.draw
    local L = ink_layout(ctx)
    local s, px, py = L.s, ctx.pointer.x, ctx.pointer.y
    local click, down = ctx.pointer.left_pressed, ctx.pointer.left_down
    if not down then state.dragging_id = nil end

    draw_backdrop(d, ctx)

    category_layout(L)
    local tabs = s_vm.tabs or {}
    local tab_count = #tabs
    local active_tab_label = ""
    local active_idx_1 = clamp(s_vm.active_tab or 1, 1, math.max(1, tab_count))

    if is_pengvin then
        if tabs[active_idx_1] then active_tab_label = tabs[active_idx_1].label end
        draw_text_tabs(d, ctx.pointer, L, tabs, active_idx_1, state, function(tab)
            viui.actions.settings_select_tab(tab.index)
        end)
    else
        local icon_sz = 40 * s
        local tab_step = math.min(64 * s, (L.list_w - 110 * s) / math.max(1, tab_count))
        local total_tabs_w = math.max(1, tab_count) * tab_step
        local strip = math.max(640 * s, total_tabs_w + 110 * s)
        local tabs_start_x = L.list_x + (strip - total_tabs_w) * 0.5
        local tab_y = L.nav_y + 3 * s
        local z_x = L.nav_x - 54 * s
        local c_x = L.list_x + strip - 28 * s
        local z_w = draw_keycap(d, z_x, tab_y + 6 * s, "Q", 28 * s, s, false)
        local c_w = draw_keycap(d, c_x, tab_y + 6 * s, "E", 28 * s, s, false)
        if click and tab_count > 1 then
            if point_in_rect(px, py, z_x - 4 * s, tab_y, z_w + 8 * s, 40 * s) then
                viui.actions.settings_select_tab((active_idx_1 - 2) % tab_count + 1)
            elseif point_in_rect(px, py, c_x - 4 * s, tab_y, c_w + 8 * s, 40 * s) then
                viui.actions.settings_select_tab(active_idx_1 % tab_count + 1)
            end
        end
        for i, tab in ipairs(tabs) do
            local tx = tabs_start_x + (i - 1) * tab_step + (tab_step - icon_sz) * 0.5
            local is_active = tab.selected
            local hov = point_in_rect(px, py, tx - 5 * s, tab_y - 4 * s, icon_sz + 10 * s, icon_sz + 8 * s)
            if is_active then
                active_tab_label = tab.label
                d.image("assets/icon_tab_frame.png", tx - 7 * s, tab_y - 6 * s, icon_sz + 14 * s, icon_sz + 12 * s, WHITE)
            elseif hov then
                d.rect(tx - 4 * s, tab_y - 4 * s, icon_sz + 8 * s, icon_sz + 8 * s, with_alpha(WHITE, 0.12), 4 * s)
            end
            local icon_path = CAT_ICONS[((i - 1) % #CAT_ICONS) + 1]
            d.image(icon_path, tx, tab_y, icon_sz, icon_sz, is_active and INK_DARK or (hov and WHITE or with_alpha(WHITE, 0.90)))
            if click and hov and not is_active then
                viui.actions.settings_select_tab(tab.index)
            end
        end
        category_title(d, L, active_tab_label, L.list_x + strip * 0.5)
    end

    local sections = s_vm.sections or {}
    local total_h = math.max(0, #sections - 1) * L.sec_gap
    for _, sec in ipairs(sections) do
        total_h = total_h + (sec.title ~= "" and L.sec_hdr_h or 0) + #(sec.items or {}) * L.row_h
    end
    local max_scroll = math.max(0, total_h - L.list_h)
    if ctx.pointer.wheel ~= 0 and point_in_rect(px, py, L.list_x - 16 * s, L.list_y, L.list_w + 56 * s, L.list_h) then
        state.scroll = clamp(state.scroll - norm_wheel(ctx.pointer.wheel) * L.row_h, 0, max_scroll)
    end
    state.scroll = clamp(state.scroll, 0, max_scroll)

    draw_scrollbar_divider(d, L.div_x, L.list_y, L.list_h, state.scroll, max_scroll, L.list_h, total_h, s)

    -- SettingsVM assigns the control map its own layout, independent of locale.
    local active_tab = tabs[active_idx_1]
    local is_controls_tab = not is_pengvin and active_tab and active_tab.layout_key == 0x23683A0D
    local focused, hovered = row_focus(sections, L.list_x, L.list_y, L.list_w, L.list_h, state.scroll,
        L.sec_hdr_h, L.row_h, L.sec_gap, px, py, state.selected_id, state.dragging_id, 0, click)
    state.selected_id = focused and focused.id
    local preview = hovered or focused
    if preview and preview.kind == "preview" then state.last_ctrl = preview.title end

    d.push_clip(L.list_x - 8 * s, L.list_y - 4 * s, L.list_w + 56 * s, L.list_h + 8 * s)
    local cy = L.list_y - state.scroll
    for _, sec in ipairs(sections) do
        if sec.title and sec.title ~= "" then
            draw_section_header(d, L, sec.title, cy)
            cy = cy + L.sec_hdr_h
        end
        for _, item in ipairs(sec.items or {}) do
            local vis = (cy + L.row_h >= L.list_y - 10 * s) and (cy <= L.list_y + L.list_h + 10 * s)
            if vis then
                local hov = hovered == item
                local selected = focused == item
                draw_row(d, L.list_x, cy, L.list_w, L.row_h, s, selected, hov)
                local disabled = item.disabled == true
                local fg = selected and INK_DARK or (disabled and INK_HEADER or INK_TEXT)
                d.font_text("sans", L.list_x + 27 * s, cy + (L.row_h - 28 * s) * 0.45, fit_line(d, "sans", item.title, 28 * s, L.list_w * 0.50), 28 * s, fg, 0)
                local value_y = cy + (L.row_h - 27 * s) * 0.45
                local kind = item.kind
                local val_cx = L.list_x + L.list_w * 0.72
                if kind == "bool" then
                    local txt = item.value_bool and "On" or "Off"
                    if selected and not disabled then
                        draw_chevron(d, L.list_x + L.list_w * 0.56, cy + L.row_h * 0.5, -1, 13 * s, INK_DARK)
                        draw_chevron(d, L.list_x + L.list_w * 0.88, cy + L.row_h * 0.5, 1, 13 * s, INK_DARK)
                    end
                    d.font_text("sans", val_cx, value_y, txt, 27 * s, fg, 1)
                    if selected and not disabled then
                        draw_option_pips(d, val_cx, cy + L.row_h - 10 * s, 2, item.value_bool and 2 or 1, s * 0.78)
                    end
                    if click and hov and not disabled then
                        viui.actions.settings_set_bool(item.id, not item.value_bool)
                    end
                elseif kind == "float" or kind == "int_slider" then
                    local minv = item.min or 0
                    local maxv = item.max or 1
                    local stepv = item.step or 1
                    local val = item.value_num or minv
                    local frac = (maxv > minv) and clamp((val - minv) / (maxv - minv), 0, 1) or 0
                    local tr_x = L.list_x + L.list_w * 0.54
                    local tr_w = L.list_w * 0.27
                    local tr_y = cy + L.row_h * 0.5
                    local track_col = selected and with_alpha(INK_DARK, 0.48) or with_alpha(WHITE, 0.28)
                    local fill_col = selected and INK_DARK or WHITE
                    d.line(tr_x, tr_y, tr_x + tr_w, tr_y, track_col, math.max(1, 1.6 * s))
                    d.line(tr_x, tr_y, tr_x + tr_w * frac, tr_y, fill_col, math.max(1, 2 * s))
                    local tx = tr_x + tr_w * frac
                    d.line(tx - 3.5 * s, tr_y + 9 * s, tx + 3.5 * s, tr_y - 9 * s, fill_col, math.max(3.0, 5 * s))
                    d.triangle(tx - 6 * s, tr_y + 13 * s, tx - 3 * s, tr_y - 2 * s, tx + 3 * s, tr_y, fill_col)
                    local val_str = (kind == "float") and string.format("%.2f", val) or tostring(math.floor(val + 0.5))
                    d.font_text("sans", L.list_x + L.list_w * 0.955, value_y, val_str, 27 * s, fg, 2)
                    if hov and click and not disabled and point_in_rect(px, py, tr_x - 10 * s, cy, tr_w + 20 * s, L.row_h) then
                        state.dragging_id = item.id
                    end
                    if state.dragging_id == item.id and down and not disabled then
                        local nf = clamp((px - tr_x) / tr_w, 0, 1)
                        local nv = minv + nf * (maxv - minv)
                        if kind == "float" then
                            viui.actions.settings_set_float(item.id, nv)
                        else
                            local snapped = minv + math.floor(((nv - minv) / math.max(1, stepv)) + 0.5) * stepv
                            viui.actions.settings_set_int(item.id, math.floor(clamp(snapped, minv, maxv) + 0.5))
                        end
                    end
                elseif kind == "enum" or kind == "int" then
                    local txt = (item.value_label and item.value_label ~= "") and item.value_label or tostring(math.floor((item.value_num or 0) + 0.5))
                    if selected and not disabled then
                        draw_chevron(d, L.list_x + L.list_w * 0.56, cy + L.row_h * 0.5, -1, 13 * s, INK_DARK)
                        draw_chevron(d, L.list_x + L.list_w * 0.88, cy + L.row_h * 0.5, 1, 13 * s, INK_DARK)
                    end
                    d.font_text("sans", val_cx, value_y, fit_line(d, "sans", txt, 27 * s, L.list_w * 0.28), 27 * s, fg, 1)
                    local pip_n = item.option_count or (item.options and #item.options or 0)
                    if selected and not disabled and pip_n > 1 then
                        draw_option_pips(d, val_cx, cy + L.row_h - 10 * s, pip_n, item.selected_option or 1, s * 0.78)
                    end
                    if click and hov and not disabled then
                        if kind == "enum" then
                            local max_i = math.max(1, (item.enum_max or 0) + 1)
                            local cur_i = item.enum_idx or 0
                            local delta = (px < val_cx) and -1 or 1
                            viui.actions.settings_set_enum(item.id, (cur_i + delta) % max_i)
                        else
                            local val = math.floor((item.value_num or 0) + 0.5)
                            local st = item.step or 1
                            local delta = (px < val_cx) and -st or st
                            local nv = clamp(val + delta, item.min or -99999, item.max or 99999)
                            viui.actions.settings_set_int(item.id, math.floor(nv + 0.5))
                        end
                    end
                elseif kind == "action" then
                    d.font_text("sans", val_cx, value_y, is_pengvin and "Run" or "Edit", 27 * s, fg, 1)
                    if click and hov and not disabled then
                        viui.actions.settings_trigger(item.id)
                    end
                elseif kind == "preview" then
                    d.font_text("sans", val_cx, value_y, "View", 27 * s, selected and INK_DARK or INK_MUTED, 1)
                end
            end
            cy = cy + L.row_h
        end
        cy = cy + L.sec_gap
    end
    d.pop_clip()

    if is_controls_tab then
        draw_control_map(d, L, state, ctx.pointer)
    else
        local info = state.dragging_id and focused or hovered or focused
        if info then
            draw_heading(d, L, L.list_y, info.title or active_tab_label, 43 * s)
            draw_hrule(d, L.right_x, L.list_y + 60 * s, L.right_w, 0.40)
            local after_y = L.list_y + 80 * s
            if is_pengvin and info.value_label and info.value_label ~= "" then
                d.font_text("sans", L.right_x, after_y, "VALUE:  " .. fit_line(d, "sans", info.value_label, 20 * s, L.right_w - 80 * s), 20 * s, INK_HEADER, 0)
                after_y = after_y + 34 * s
            end
            local desc = (info.desc and info.desc ~= "") and info.desc or "Adjust this option to customize gameplay and visuals."
            after_y = draw_wrapped(d, "sans", L.right_x, after_y, L.right_w, desc, 21 * s, INK_TEXT, 29 * s)
            if info.disabled and info.disabled_reason and info.disabled_reason ~= "" then
                after_y = draw_wrapped(d, "sans", L.right_x, after_y + 12 * s, L.right_w, info.disabled_reason, 19 * s, INK_VERMILION, 26 * s)
            end
            if info.options and #info.options > 0 then
                local oy = after_y + 24 * s
                local ostep = 32 * s
                local visible = math.max(0, math.floor((L.list_y + L.list_h - oy) / ostep))
                local first = clamp((info.selected_option or 1) - math.floor(visible / 2), 1, math.max(1, #info.options - visible + 1))
                for oi = first, math.min(#info.options, first + visible - 1) do
                    local opt = fit_line(d, "sans", info.options[oi], 20 * s, L.right_w)
                    d.font_text("sans", L.right_x, oy, opt, 20 * s, oi == info.selected_option and INK_TEXT or INK_MUTED, 0)
                    oy = oy + ostep
                end
            end
        end
    end

    local legend = {}
    if is_pengvin then
        legend[#legend + 1] = { key = "R", label = "Next Pack", on_click = function() viui.actions.next_pack() end }
        legend[#legend + 1] = { label = "Stock PengVIn", width = 148, on_click = function() viui.actions.settings_toggle_stock() end }
    else
        if active_tab and active_tab.layout_key == 0xE4DF46D5 and viui.actions.settings_restore_defaults then
            legend[#legend + 1] = { label = "Restore Defaults", width = 166, on_click = function() viui.actions.settings_restore_defaults() end }
        end
        legend[#legend + 1] = { label = "Stock UI", width = 112, on_click = function() viui.actions.settings_toggle_stock() end }
    end
    legend[#legend + 1] = { key = "Esc", label = "Back", on_click = function() viui.actions.settings_back() end }
    draw_legend_items(d, ctx.pointer, L, legend)
    return true
end

function on_render_settings(ctx)
    return render_settings_page(ctx, settings_state, false)
end

function on_render_pengvin(ctx)
    return render_settings_page(ctx, pengvin_state, true)
end

--------------------------------------------------------------------------------
-- 4. HELP (`on_render_help`) — unified shell + rich text runs
--------------------------------------------------------------------------------

local help_view = { list = 0, page = 0, first_tab = 1 }

function on_render_help(ctx)
    local help, p, d = ctx.help, ctx.pointer, viui.draw
    if not help or not help.active or not help.vm_attached or #(help.categories or {}) == 0 or #(help.articles or {}) ~= help.entry_count then
        help_view.category = nil
        return false
    end
    local current
    for i, cat in ipairs(help.categories) do
        if cat.active then current = i end
    end
    if not current then return false end
    ensure_fonts()
    local L = ink_layout(ctx)
    local s = L.s
    local changed = help_view.category ~= help.primary_index or help_view.scale ~= s or help_view.tab_count ~= #help.categories
    help_view.tab_count = #help.categories
    local selected = changed or help_view.ordinal ~= help.secondary_index
    if changed then help_view.list = 0 end
    if selected then help_view.page = 0 end
    help_view.category, help_view.ordinal, help_view.scale = help.primary_index, help.secondary_index, s
    local wheel = norm_wheel(p.wheel)

    draw_backdrop(d, ctx)
    category_layout(L)
    draw_text_tabs(d, p, L, help.categories, current, help_view, function(cat)
        viui.actions.help_select(cat.source_index, 0)
    end)

    -- Left column: sectioned article list
    local rows, height = {}, 0
    local function add(label, art)
        local px_sz = math.round((art and 28 or 23) * s)
        local lines = wrap_lines(d, "sans", label, px_sz, L.list_w - 56 * s)
        local step = (art and 36 or 28) * s
        local rh = #lines * step + (art and 36 or 18) * s
        table.insert(rows, { top = height, h = rh, lines = lines, px = px_sz, step = step, art = art })
        if selected and art and art.active then
            help_view.list = clamp(help_view.list, height + rh - L.list_h, height)
        end
        height = height + rh
    end
    for _, section in ipairs(help.sections or {}) do
        if section.label ~= "" then add(string.upper(section.label), nil) end
        for _, art in ipairs(section.articles or {}) do add(art.label, art) end
    end
    local inside_list = point_in_rect(p.x, p.y, L.list_x, L.list_y, L.list_w, L.list_h)
    local list_max = math.max(0, height - L.list_h)
    help_view.list = clamp(help_view.list - (inside_list and wheel or 0) * L.row_h, 0, list_max)
    draw_scrollbar_divider(d, L.div_x, L.list_y, L.list_h, help_view.list, list_max, L.list_h, height, s)

    d.push_clip(L.list_x - 8 * s, L.list_y - 4 * s, L.list_w + 56 * s, L.list_h + 8 * s)
    for _, row in ipairs(rows) do
        local cy, art = L.list_y + row.top - help_view.list, row.art
        if cy + row.h > L.list_y and cy < L.list_y + L.list_h then
            local hov = art and inside_list and point_in_rect(p.x, p.y, L.list_x, cy, L.list_w, row.h)
            if hov and p.left_pressed then
                viui.actions.help_select(help.primary_index, art.ordinal)
            end
            if art then
                draw_row(d, L.list_x, cy, L.list_w, row.h, s, art.active, hov)
                for i, line in ipairs(row.lines) do
                    d.font_text("sans", L.list_x + 22 * s, cy + 20 * s + (i - 1) * row.step, line, row.px, art.active and INK_DARK or INK_TEXT, 0)
                end
            else
                for i, line in ipairs(row.lines) do
                    d.font_text("sans", L.list_x + 12 * s, cy + 9 * s + (i - 1) * row.step, line, row.px, INK_HEADER, 0)
                end
            end
        end
    end
    d.pop_clip()

    -- Right column: independently scrollable reader
    local title_px, body_px = math.round(43 * s), math.round(24 * s)
    local title_step, body_step = 56 * s, 34 * s
    local heading = wrap_lines(d, "serif", help.title or "", title_px, L.right_w - 16 * s)
    local body_lines, rich_lines
    if has_rich_runs(help.runs) then
        body_lines, rich_lines = layout_help_runs(d, help.runs, body_px, L.right_w - 16 * s, s)
    else
        body_lines = wrap_lines(d, "sans", help.description or "", body_px, L.right_w - 16 * s)
    end
    help_view.layout = { body = body_lines, rich = rich_lines }
    local rule_off = #heading * title_step + 14 * s
    local body_off = rule_off + 24 * s
    local reader_h = body_off + #body_lines * body_step
    local page_max = math.max(0, reader_h - L.list_h)
    local inside_page = point_in_rect(p.x, p.y, L.right_x - 16 * s, L.list_y, L.right_w + 32 * s, L.list_h)
    help_view.page = clamp(help_view.page - (inside_page and wheel or 0) * body_step * 3, 0, page_max)

    d.push_clip(L.right_x - 8 * s, L.list_y, L.right_w + 24 * s, L.list_h)
    local top = L.list_y - help_view.page
    for i, line in ipairs(heading) do
        local ly = top + (i - 1) * title_step
        if ly >= L.list_y - 0.01 and ly + title_px <= L.list_y + L.list_h then
            draw_heading(d, L, ly, line, title_px)
        end
    end
    if top + rule_off >= L.list_y and top + rule_off < L.list_y + L.list_h then
        draw_hrule(d, L.right_x, top + rule_off, L.right_w, 0.42)
    end
    for i, line in ipairs(body_lines) do
        local ly = top + body_off + (i - 1) * body_step
        if ly + (rich_lines and body_step or body_px) > L.list_y + L.list_h + 0.01 then break end
        if ly >= L.list_y - 0.01 then
            if rich_lines then
                draw_help_line(d, rich_lines[i], L.right_x, ly, body_step, body_px, s)
            else
                d.font_text("sans", L.right_x, ly, line, body_px, INK_TEXT, 0)
            end
        end
    end
    d.pop_clip()
    if page_max > 0 then
        draw_scrollbar_divider(d, L.right_x + L.right_w + 6 * s, L.list_y, L.list_h, help_view.page, page_max, L.list_h, reader_h, s)
    end

    d.font_text("sans", L.list_x, L.legend_y + 4 * s, string.format("%d / %d", (help.secondary_index or 0) + 1, help.entry_count or 0), 21 * s, INK_MUTED, 0)
    draw_legend_items(d, p, L, {
        { key = "Esc", label = "Back", on_click = viui.actions.help_back },
    })
    return true
end

--------------------------------------------------------------------------------
-- 5. SAVE / LOAD (`on_render_saveload`) — unified shell + confirmation modal
--------------------------------------------------------------------------------

local save_view = { list = 0, page = 0, confirm = nil }

function on_saveload_dismiss_confirm()
    if not save_view.confirm then return false end
    save_view.confirm = nil
    return true
end

function on_render_saveload(ctx)
    local page, p, d = ctx.saveload, ctx.pointer, viui.draw
    if not page or not page.active then
        save_view.mode = nil
        save_view.confirm = nil
        return false
    end
    ensure_fonts()
    local L = ink_layout(ctx)
    local s = L.s
    local heading = page.mode == "load" and "LOAD GAME" or "SAVE GAME"

    draw_backdrop(d, ctx)
    d.image("assets/brush_tab.png", L.nav_x - 6 * s, L.nav_y - 4 * s, 210 * s, L.nav_h + 8 * s, WHITE)
    d.font_text("sans", L.nav_x + 99 * s, L.nav_y + 10 * s, heading, 24 * s, INK_DARK, 1)
    draw_hrule(d, L.rule_x, L.rule_y, L.rule_w, 0.48)

    if not page.vm_attached then
        save_view.mode = nil
        save_view.confirm = nil
        d.font_text("serif", L.list_x, L.list_y, "LOADING...", 36 * s, INK_TEXT, 0)
        return true
    end

    local selected = page.slots[page.selected_index]
    local slot = selected and selected.physical_slot
    local reset = save_view.mode ~= page.mode or save_view.scale ~= s
    local changed = reset or save_view.slot ~= slot or save_view.index ~= page.selected_index
    if reset then save_view.list = 0; save_view.confirm = nil end
    if changed then save_view.page = 0; save_view.confirm = nil end
    if not page.ready then save_view.confirm = nil end
    save_view.mode, save_view.scale = page.mode, s
    save_view.slot, save_view.index = slot, page.selected_index

    local wheel = norm_wheel(p.wheel)
    local bg_p = save_view.confirm and { x = -1000, y = -1000, wheel = 0, left_pressed = false } or p

    -- Left column: slot list
    local rows, height = {}, 0
    local title_px, meta_px = math.round(27 * s), math.round(18 * s)
    local lstep = 34 * s
    for i, sl in ipairs(page.slots or {}) do
        local badge = sl.is_damaged and "DAMAGED" or (sl.is_autosave and "AUTOSAVE" or "")
        local stamp = (sl.date or "") .. "  " .. (sl.time or "")
        local lines = wrap_lines(d, "sans", sl.title or "", title_px, L.list_w - 220 * s)
        local rh = math.max(L.row_h, #lines * lstep + 20 * s)
        rows[i] = { top = height, h = rh, lines = lines, stamp = stamp, badge = badge }
        if changed and i == page.selected_index then
            save_view.list = clamp(save_view.list, height + rh - L.list_h, height)
        end
        height = height + rh
    end
    local inside_list = point_in_rect(bg_p.x, bg_p.y, L.list_x, L.list_y, L.list_w, L.list_h)
    local list_max = math.max(0, height - L.list_h)
    save_view.list = clamp(save_view.list - (inside_list and wheel or 0) * L.row_h, 0, list_max)
    draw_scrollbar_divider(d, L.div_x, L.list_y, L.list_h, save_view.list, list_max, L.list_h, height, s)

    d.push_clip(L.list_x - 8 * s, L.list_y - 4 * s, L.list_w + 56 * s, L.list_h + 8 * s)
    for i, row in ipairs(rows) do
        local cy = L.list_y + row.top - save_view.list
        if cy < L.list_y + L.list_h and cy + row.h > L.list_y then
            local active = i == page.selected_index
            local hov = inside_list and point_in_rect(bg_p.x, bg_p.y, L.list_x, cy, L.list_w, row.h)
            if hov and bg_p.left_pressed then viui.actions.saveload_select(page.slots[i].index) end
            draw_row(d, L.list_x, cy, L.list_w, row.h, s, active, hov)
            local fg = active and INK_DARK or INK_TEXT
            local sub = active and with_alpha(INK_DARK, 0.72) or INK_MUTED
            for j, line in ipairs(row.lines) do
                d.font_text("sans", L.list_x + 22 * s, cy + (row.h - #row.lines * lstep) * 0.5 + (j - 1) * lstep, line, title_px, fg, 0)
            end
            d.font_text("sans", L.list_x + L.list_w - 18 * s, cy + 12 * s, fit_line(d, "sans", row.stamp, meta_px, 190 * s), meta_px, sub, 2)
            if row.badge ~= "" then
                d.font_text("sans", L.list_x + L.list_w - 18 * s, cy + 36 * s, row.badge, 16 * s, active and INK_VERMILION or INK_HEADER, 2)
            end
        end
    end
    d.pop_clip()

    -- Right column: scrollable selected slot metadata + description
    if selected then
        local title_px, body_px = math.round(43 * s), math.round(23 * s)
        local title_step, body_step = 56 * s, 32 * s
        local title_lines = wrap_lines(d, "serif", selected.title or "", title_px, L.right_w)
        local stamp = (selected.date or "") .. (selected.time ~= "" and ("  •  " .. selected.time) or "")
        local desc_lines = wrap_lines(d, "sans", selected.description or "", body_px, L.right_w - 8 * s)
        save_view.layout = { body = desc_lines }
        local rule_off = #title_lines * title_step + 6 * s
        local meta_off = rule_off + 16 * s
        local body_off = meta_off + (stamp ~= "" and 30 * s or 0) + ((selected.mission_title and selected.mission_title ~= "") and 32 * s or 0) + 8 * s
        local total_detail_h = body_off + #desc_lines * body_step
        local detail_max = math.max(0, total_detail_h - L.list_h)
        local inside_detail = point_in_rect(bg_p.x, bg_p.y, L.right_x - 16 * s, L.list_y, L.right_w + 32 * s, L.list_h)
        save_view.page = clamp(save_view.page - (inside_detail and wheel or 0) * body_step * 3, 0, detail_max)

        d.push_clip(L.right_x - 4 * s, L.list_y, L.right_w + 8 * s, L.list_h)
        local top = L.list_y - save_view.page
        for i, line in ipairs(title_lines) do
            local ly = top + (i - 1) * title_step
            if ly >= L.list_y - 0.01 and ly + title_px <= L.list_y + L.list_h then
                draw_heading(d, L, ly, line, title_px)
            end
        end
        if top + rule_off >= L.list_y and top + rule_off < L.list_y + L.list_h then
            draw_hrule(d, L.right_x, top + rule_off, L.right_w, 0.42)
        end
        local my = top + meta_off
        if stamp ~= "" then
            if my >= L.list_y - 0.01 and my + 19 * s <= L.list_y + L.list_h then
                d.font_text("sans", L.right_x, my, stamp, 19 * s, INK_HEADER, 0)
            end
            my = my + 30 * s
        end
        if selected.mission_title and selected.mission_title ~= "" then
            if my >= L.list_y - 0.01 and my + 21 * s <= L.list_y + L.list_h then
                d.font_text("sans", L.right_x, my, selected.mission_title, 21 * s, INK_MUTED, 0)
            end
        end
        for i, line in ipairs(desc_lines) do
            local ly = top + body_off + (i - 1) * body_step
            if ly + body_px > L.list_y + L.list_h then break end
            if ly >= L.list_y - 0.01 then
                d.font_text("sans", L.right_x, ly, line, body_px, INK_TEXT, 0)
            end
        end
        d.pop_clip()
        if detail_max > 0 then
            draw_scrollbar_divider(d, L.right_x + L.right_w + 6 * s, L.list_y, L.list_h, save_view.page, detail_max, L.list_h, total_detail_h, s)
        end
    end

    d.font_text("sans", L.list_x, L.legend_y + 4 * s, string.format("%d / %d", page.selected_index or 0, page.slot_count or 0), 21 * s, INK_MUTED, 0)
    local act_label = selected and selected.action == "overwrite" and "OVERWRITE" or (page.mode == "load" and "LOAD" or "SAVE")
    local can_primary = page.ready and selected and selected.can_action and not save_view.confirm
    local can_delete = page.ready and selected and selected.can_delete and not save_view.confirm
    draw_legend_items(d, p, L, {
        { label = "Delete", width = 112, enabled = can_delete, on_click = function() save_view.confirm = { kind = "delete", slot = slot, title = selected.title } end },
        { label = act_label, width = 136, primary = true, enabled = can_primary, on_click = function()
            if selected.action == "save" then
                viui.actions.saveload_confirm(slot)
            else
                save_view.confirm = { kind = selected.action, slot = slot, title = selected.title }
            end
        end },
        { key = "Esc", label = "Back", on_click = function()
            if not on_saveload_dismiss_confirm() then viui.actions.saveload_back() end
        end },
    })

    if save_view.confirm then
        local cf = save_view.confirm
        d.rect(0, 0, L.sw, L.sh, with_alpha(INK_DARK, 0.72), 0)
        local cw, ch = 620 * s, 268 * s
        local cx, cy = (L.sw - cw) * 0.5, (L.sh - ch) * 0.5
        d.rect(cx, cy, cw, ch, with_alpha(INK_DARK, 0.96), 3 * s)
        d.outline(cx, cy, cw, ch, INK_VERMILION, 3 * s, 1.0)
        local ctitle = cf.kind == "delete" and "DELETE SAVE?" or (cf.kind == "overwrite" and "OVERWRITE SAVE?" or "LOAD SAVE?")
        draw_diamond(d, cx + 38 * s, cy + 54 * s, 10 * s, INK_VERMILION)
        d.font_text("serif", cx + 62 * s, cy + 32 * s, ctitle, 34 * s, INK_TEXT, 0)
        draw_hrule(d, cx + 28 * s, cy + 88 * s, cw - 56 * s)
        d.font_text("sans", cx + 34 * s, cy + 112 * s, fit_line(d, "sans", cf.title or "", 23 * s, cw - 68 * s), 23 * s, INK_MUTED, 0)
        if draw_pill_btn(d, p, cx + 64 * s, cy + ch - 78 * s, 210 * s, 48 * s, "CONFIRM", s, true, true) then
            if cf.kind == "delete" then
                viui.actions.saveload_delete(cf.slot)
            else
                viui.actions.saveload_confirm(cf.slot)
            end
            save_view.confirm = nil
        end
        if draw_pill_btn(d, p, cx + cw - 274 * s, cy + ch - 78 * s, 210 * s, 48 * s, "CANCEL", s, true, false) then
            save_view.confirm = nil
        end
    end
    return true
end

--------------------------------------------------------------------------------
-- 6. ALERT MODAL (`on_render_alert`) — centered Ink & Blade modal
--------------------------------------------------------------------------------

local alert_scroll, alert_title, alert_body = 0, nil, nil

function on_render_alert(ctx)
    local alert, p, d = ctx.alert, ctx.pointer, viui.draw
    if not alert or not alert.active then
        alert_title, alert_body = nil, nil
        return false
    end
    ensure_fonts()
    local L = ink_layout(ctx)
    local s = L.s
    local w, h = 880 * s, 500 * s
    local x, y = (L.sw - w) * 0.5, (L.sh - h) * 0.5
    local left, inner = x + 44 * s, w - 88 * s
    local top, bottom = y + 28 * s, y + h - 104 * s
    local body_w = inner - 16 * s
    local heading = wrap_lines(d, "serif", alert.title or "", 38 * s, body_w - 40 * s)
    local title_step, body_px, step = 48 * s, 24 * s, 32 * s
    local lines = wrap_lines(d, "sans", alert.body or "", body_px, body_w)
    -- Keep short headings fixed. Long headings scroll with the body at full size.
    local body_offset = #heading * title_step + 42 * s
    local scroll_top = #heading > 3 and top or top + body_offset
    local limit = math.max(0, top + body_offset + #lines * step - bottom)
    if alert_title ~= alert.title or alert_body ~= alert.body then
        alert_scroll = 0
        alert_title, alert_body = alert.title, alert.body
    end
    if point_in_rect(p.x, p.y, left, scroll_top, inner, bottom - scroll_top) then
        alert_scroll = alert_scroll - norm_wheel(p.wheel) * step * 3
    end
    alert_scroll = clamp(alert_scroll, 0, limit)

    draw_backdrop(d, ctx)
    d.rect(x, y, w, h, with_alpha(INK_DARK, 0.96), 3 * s)
    d.outline(x, y, w, h, with_alpha(INK_TEXT, 0.20), 3 * s, 1.0)
    local heading_y = top - (#heading > 3 and alert_scroll or 0)
    d.push_clip(left - 4 * s, top, inner, bottom - top)
    draw_diamond(d, left + 10 * s, heading_y + title_step * 0.5, 13 * s, INK_VERMILION)
    for i, line in ipairs(heading) do
        local ly = heading_y + (i - 1) * title_step
        if ly >= bottom then break end
        if ly + title_step > top then
            d.font_text("serif", left + 38 * s, ly, line, 38 * s, INK_TEXT, 0)
        end
    end
    draw_hrule(d, left, heading_y + body_offset - 22 * s, body_w)
    d.pop_clip()
    local body_y = top + body_offset - alert_scroll
    d.push_clip(left, scroll_top, body_w, bottom - scroll_top)
    for i = math.max(1, math.floor((scroll_top - body_y) / step) + 1), #lines do
        local ly = body_y + (i - 1) * step
        if ly >= bottom then break end
        d.font_text("sans", left, ly, lines[i], body_px, INK_TEXT, 0)
    end
    d.pop_clip()
    if limit > 0 then
        local visible = bottom - scroll_top
        draw_scrollbar_divider(d, left + inner, scroll_top, visible, alert_scroll, limit, visible, visible + limit, s)
    end

    local bw, bh, gap = 240 * s, 48 * s, 16 * s
    local right, by = x + w - 44 * s, y + h - 76 * s
    local function button_label(label, suffix)
        local width = bw - 16 * s - d.font_measure("sans", suffix, 19 * s)
        return fit_line(d, "sans", string.upper(label), 19 * s, width) .. suffix
    end
    if alert.has_cancel then
        if draw_pill_btn(d, p, right - 2 * bw - gap, by, bw, bh, button_label(alert.cancel_label, " [Esc]"), s, true, false) then
            viui.actions.alert_cancel()
        end
    end
    if draw_pill_btn(d, p, right - bw, by, bw, bh, button_label(alert.confirm_label, " [Enter]"), s, true, true) then
        viui.actions.alert_confirm()
    end
    return true
end

--------------------------------------------------------------------------------
-- 7. PHOTO STUDIO (`on_render_photo`) — Ink & Blade rail, clear camera view
--------------------------------------------------------------------------------

local PHOTO_TABS = { "Camera", "Effects", "Lighting", "Vehicle", "Overlays" }
local photo_drag, photo_hold, photo_drag_live
local photo_scroll, photo_tab, photo_selected = 0, nil, nil

local function photo_text(d, x, y, text, px, width, color, align, font)
    font = font or "sans"
    local size = px * math.min(1, width / math.max(1, d.font_measure(font, text, px)))
    d.font_text(font, x, y + (px - size) / 2, text, size, color, align)
end

local function photo_button(d, p, x, y, w, h, label, enabled, accent, within)
    local hover = enabled and within ~= false and point_in_rect(p.x, p.y, x, y, w, h)
    d.rect(x, y, w, h, (hover or accent) and INK_VERMILION or HAIRLINE, 4)
    photo_text(d, x + w / 2, y + (h - 12) / 2, label, 12, w - 6,
        enabled and INK_TEXT or with_alpha(INK_MUTED, 0.6), 1)
    return hover and p.left_pressed
end

local function photo_row(d, ui, p, row, x, y, w, list_y, list_h, dt)
    local h, right = 50, x + w - 8
    local within = point_in_rect(p.x, p.y, x, list_y, w, list_h)
    local hover = within and not row.disabled and point_in_rect(p.x, p.y, x, y, w, h)
    local ink = row.disabled and with_alpha(INK_MUTED, 0.6) or INK_TEXT
    draw_row(d, x, y, w - 6, h, 0.5, row.selected, hover)
    if row.selected then ink = INK_DARK end

    local clicked = false
    local function step_button(bx, bw, label, delta, accent)
        if photo_button(d, p, bx, y + 10, bw, 25, label, not row.disabled, accent, within)
            and hover then
            ui.photo_step(row.index, delta)
            clicked = true
            if row.kind ~= "toggle" and p.left_down then
                photo_hold = { row = row.index, delta = delta, delay = 0.32 }
            end
        elseif photo_hold and photo_hold.row == row.index and photo_hold.delta == delta
            and hover and point_in_rect(p.x, p.y, bx, y + 10, bw, 25) then
            photo_hold.delay = photo_hold.delay - dt
            if photo_hold.delay <= 0 then
                ui.photo_step(row.index, delta)
                photo_hold.delay = photo_hold.delay + 0.055
            end
            photo_hold.live = true
        end
    end

    local name_y = y + 17
    local label_width = w - 92
    if row.kind == "slider" then
        name_y, label_width = y + 14, w - 148
        step_button(right - 102, 24, "‹", -1)
        step_button(right - 24, 24, "›", 1)
        photo_text(d, right - 51, y + 15, row.value, 14, 46, ink, 1)
        local bx, bw, by = x + 12, w - 24, y + 39
        local center = row.meter_start_frac
        local start = center > 0.05 and center < 0.95 and center or 0
        local v = row.meter_frac
        if hover and p.left_pressed and point_in_rect(p.x, p.y, bx, by - 4, bw, 14) then
            photo_drag, clicked = row.index, true
        end
        if photo_drag == row.index and not row.disabled then
            v = clamp((p.x - bx) / bw, 0, 1)
            photo_drag_live = true
            ui.photo_set_frac(row.index, v)
        end
        d.rect(bx, by, bw, 3, HAIRLINE, 1)
        if v ~= start then
            d.rect(bx + bw * math.min(v, start), by, bw * math.abs(v - start), 3,
                row.disabled and INK_MUTED or INK_VERMILION, 1)
        end
        if start > 0 then d.rect(bx + bw * start - 1, by - 2, 2, 7, INK_MUTED, 1) end
        d.rect(bx + bw * v - 4, by - 3, 8, 9, ink, 4)
    elseif row.kind == "toggle" then
        step_button(right - 54, 54, row.toggle_on and "ON" or "OFF",
            row.toggle_on and -1 or 1, row.toggle_on and not row.disabled)
    elseif row.kind == "enum" then
        label_width = w - 184
        local pill_x = right - 151
        d.rect(pill_x, y + 10, 112, 25, HAIRLINE, 4)
        step_button(pill_x, 20, "‹", -1)
        step_button(pill_x + 92, 20, "›", 1)
        photo_text(d, pill_x + 56, y + 16, row.value, 14, 69, ink, 1)
        photo_text(d, right, y + 17, row.enum_index .. "/" .. row.enum_count, 12, 35, row.selected and INK_DARK or INK_MUTED, 2)
    else
        label_width = w - 135
        local status = row.value ~= "" and row.value or "+"
        d.outline(right - 106, y + 10, 106, 25, HAIRLINE, 4, 1)
        photo_text(d, right - 53, y + 16, status, 14, 94, ink, 1)
    end
    photo_text(d, x + 12, name_y, row.label, 16, label_width, ink, 0)
    if hover and p.left_pressed and not clicked then
        if row.kind == "slot" and row.selected then
            ui.photo_activate_row(row.index)
        else
            ui.photo_select_row(row.index)
        end
    end
end

local function photo_hints(d, photo, sw, sh, panel_right)
    local hints, restore = {}, nil
    for _, prompt in ipairs(photo.prompts or {}) do
        local label = string.upper(prompt.label)
        if prompt.node_id == "0xdca9a448e8ea183f" and label ~= "" then
            restore = label
        elseif label ~= "" then
            table.insert(hints, label .. (prompt.key ~= "" and "  [" .. prompt.key .. "]" or ""))
        end
    end
    local available = sw - panel_right - 40
    if #hints > 0 and available > 100 then
        local caption = table.concat(hints, "    ·    ")
        local lines = wrap_lines(d, "sans", caption, 14, available - 24)
        local bw = 0
        for _, line in ipairs(lines) do bw = math.max(bw, d.font_measure("sans", line, 14)) end
        local bh = #lines * 18 + 14
        local x, y = sw - 20 - bw - 24, sh - 20 - bh
        d.rect(x, y, bw + 24, bh, with_alpha(INK_DARK, 0.88), 4)
        d.outline(x, y, bw + 24, bh, HAIRLINE, 4, 1)
        for i, line in ipairs(lines) do
            d.font_text("sans", x + bw + 12, y + 7 + (i - 1) * 18, line, 14, INK_TEXT, 2)
        end
    end
    return restore
end

function on_render_photo(ctx)
    local photo, p, d, ui = ctx.photo, ctx.pointer, viui.draw, viui.actions
    if not photo or not photo.active or photo.ui_hidden then
        photo_scroll, photo_tab, photo_selected, photo_drag, photo_hold = 0, nil, nil, nil, nil
        return photo ~= nil and photo.active
    end
    if ctx.photo_reset then photo_scroll, photo_tab, photo_selected = 0, nil, nil end
    if not p.left_down or p.left_released or p.left_pressed or photo_tab ~= photo.active_tab then
        photo_drag, photo_hold = nil, nil
    end
    photo_drag_live = false
    if photo_hold then photo_hold.live = false end
    ensure_fonts()
    local sw, sh = ctx.screen.width, ctx.screen.height
    local x, y = 20, 20
    local w, h = math.max(336, math.min(392, math.floor(sw * 0.285))), math.min(684, sh - 40)
    local left, inner, bottom = x + 12, w - 24, y + h
    local right = left + inner
    ui.set_photo_capture_zone(x, y, w, h)

    draw_backdrop(d, ctx, x, y, w, h)
    d.outline(x, y, w, h, with_alpha(INK_TEXT, 0.16), 5, 1)
    draw_diamond(d, left + 9, y + 28, 10, INK_VERMILION)
    photo_text(d, left + 24, y + 16, "PHOTO STUDIO", 22, inner - 174, INK_TEXT, 0, "serif")
    local title = photo.tab_title ~= "" and photo.tab_title or PHOTO_TABS[photo.active_tab + 1] or ""
    d.rect(right - 134, y + 16, 75, 24, HAIRLINE, 4)
    photo_text(d, right - 96.5, y + 22, string.upper(title), 12, 67, INK_MUTED, 1)
    if photo_button(d, p, right - 54, y + 16, 25, 24, "‹ Q", true) then ui.photo_action("prev_tab") end
    if photo_button(d, p, right - 25, y + 16, 25, 24, "E ›", true) then ui.photo_action("next_tab") end

    local tab_w = inner / #PHOTO_TABS
    draw_hrule(d, left, y + 81, inner)
    for i, label in ipairs(PHOTO_TABS) do
        local tx = left + (i - 1) * tab_w
        local active = photo.active_tab == i - 1
        local hover = point_in_rect(p.x, p.y, tx, y + 49, tab_w, 31) and p.x < tx + tab_w
        if hover and p.left_pressed then ui.photo_select_tab(i - 1) end
        if active then
            d.image("assets/brush_tab.png", tx + 1, y + 48, tab_w - 2, 31, WHITE)
        elseif hover then
            d.rect(tx + 3, y + 49, tab_w - 6, 30, HAIRLINE, 3)
        end
        photo_text(d, tx + tab_w / 2, y + 57, label, 14, tab_w - 10, active and INK_DARK or (hover and INK_TEXT or INK_MUTED), 1)
    end

    local list_y, footer_y, step = y + 93, bottom - 93, 54
    local list_h = math.max(0, footer_y - list_y - 8)
    local limit = math.max(0, #(photo.rows or {}) * step - list_h)
    if photo_tab ~= photo.active_tab then photo_scroll, photo_selected = 0, nil end
    if photo_selected ~= photo.selected_row then
        for i, row in ipairs(photo.rows or {}) do
            if row.index == photo.selected_row then
                local top = (i - 1) * step
                photo_scroll = clamp(photo_scroll, top + step - list_h, top)
                break
            end
        end
    end
    photo_tab, photo_selected = photo.active_tab, photo.selected_row
    local wheel = norm_wheel(p.wheel)
    if not photo_drag and point_in_rect(p.x, p.y, left, list_y, inner, list_h) then
        photo_scroll = photo_scroll - wheel * step
    end
    photo_scroll = clamp(photo_scroll, 0, limit)
    if list_h > 0 then
        d.push_clip(left, list_y, inner, list_h)
        for i = math.floor(photo_scroll / step) + 1, #(photo.rows or {}) do
            local ry = list_y + (i - 1) * step - photo_scroll
            if ry >= list_y + list_h then break end
            photo_row(d, ui, p, photo.rows[i], left, ry, inner - 7, list_y, list_h, ctx.time.dt)
        end
        d.pop_clip()
        if limit > 0 then
            draw_scrollbar_divider(d, right - 2, list_y, list_h, photo_scroll, limit, list_h, #(photo.rows or {}) * step, 0.65)
        end
    end

    if photo_hold and not photo_hold.live and not p.left_pressed then photo_hold = nil end
    if photo_drag_live and p.left_down then
        ui.set_photo_capture_zone(0, 0, sw, sh)
    else
        photo_drag = nil
    end
    draw_hrule(d, left, footer_y, inner)
    local lines = wrap_lines(d, "sans", photo.description or "", 14, inner)
    for i = 1, math.min(2, #lines) do
        local line = lines[i]
        if i == 2 and #lines > 2 then line = line .. "…" end
        photo_text(d, left, footer_y + 9 + (i - 1) * 16, line, 14, inner, INK_MUTED, 0)
    end
    local restore = photo_hints(d, photo, sw, sh, x + w)
    local actions = { { "Enter" }, { restore, "restore" }, { "HIDE UI", "hide_ui" }, { "Esc" } }
    local button_w = (inner - 18) / #actions
    for i, action in ipairs(actions) do
        if action[1] and photo_button(d, p, left + (i - 1) * (button_w + 6), bottom - 41, button_w, 29, action[1], action[2] ~= nil, false) then
            ui.photo_action(action[2])
        end
    end

    if photo.toast_visible and photo.toast_text ~= "" then
        local max_w = math.min(sw - 40, 440)
        local tw = math.min(max_w, math.max(120, d.font_measure("sans", photo.toast_text, 16) + 42))
        local tx = math.max(x + w + 12, (sw - tw) / 2)
        tw = math.min(tw, sw - tx - 20)
        if tw > 32 then
            d.rect(tx, y, tw, 36, with_alpha(INK_DARK, 0.94), 5)
            d.outline(tx, y, tw, 36, HAIRLINE, 5, 1)
            draw_diamond(d, tx + 16, y + 18, 8, INK_VERMILION)
            photo_text(d, tx + (tw + 14) / 2, y + 10, photo.toast_text, 16, tw - 36, INK_TEXT, 1)
        end
    end
    return true
end

end

do
-- Survival Cross v0.2.7 — Near-1:1 minimalist shoulder-anchored cross weapon/item selector & corner HUD.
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

end


--------------------------------------------------------------------------------
-- NEON RETRO-MODERN CAR STEREO RADIO DECK (`on_render_radio`)
--------------------------------------------------------------------------------
do
    local CYAN    = { 0.00, 0.94, 1.00, 1.0 }
    local MAGENTA = { 1.00, 0.18, 0.58, 1.0 }
    local AMBER   = { 1.00, 0.69, 0.13, 1.0 }
    local VIOLET  = { 0.62, 0.25, 1.00, 1.0 }
    local CHASSIS = { 0.035, 0.043, 0.075, 0.94 }
    local CARD_BG = { 0.06, 0.075, 0.125, 0.88 }
    local WHITE   = { 0.96, 0.98, 1.00, 1.0 }
    local MUTED   = { 0.62, 0.70, 0.82, 0.88 }

    local function rgba(c, a) return { c[1], c[2], c[3], a } end
    local function clamp(v, lo, hi)
        if v < lo then return lo end
        if v > hi then return hi end
        return v
    end
    local function hit(px, py, x, y, w, h)
        return px >= x and py >= y and px <= x + w and py <= y + h
    end
    local function fmt_time(sec)
        sec = math.max(0, math.floor(sec or 0))
        return string.format("%d:%02d", math.floor(sec / 60), sec % 60)
    end

    local needle_norm = 0.0
    local scroll_row = 0
    local focus_idx = 1
    local dragging_seek = false
    local dragging_vol = false

    local modes = {{"vehicle","VEHICLE"}, {"radio","RADIO"}, {"on_demand","ON DEMAND"}}
    local standalone = "radio"
    local radio_session = nil
    local function draw_deck_header(ctx, active, x, y, w, s, passive)
        local d, p = viui.draw, ctx.pointer
        local choice = nil
        local pitch = w / 3
        d.rect(x, y, w, 36*s, CHASSIS, 8*s)
        for i, mode in ipairs(modes) do
            local tx = x + (i-1)*pitch
            local selected = active == mode[1] or (i == 3 and active == "episodes")
            local hover = not passive and hit(p.x, p.y, tx, y, pitch, 36*s)
            local col = selected and CYAN or (hover and WHITE or MUTED)
            d.rect(tx + 2*s, y, pitch - 4*s, 36*s, rgba(col, hover and 0.24 or (selected and 0.16 or 0.05)), 7*s)
            d.font_text("cond", tx + pitch/2, y + 8*s, mode[2], 16*s, col, 1)
            if selected then
                d.gradient(tx + 9*s, y + 33*s, pitch - 18*s, 2*s, MAGENTA, CYAN, CYAN, MAGENTA)
            end
            if hover and p.left_pressed then choice = mode[1] end
        end
        return choice
    end

    local function draw_eq_bars(ctx, spectrum, x, base, w, h)
        local d, r = viui.draw, ctx.radio
        local playing = r.radio_on and not r.paused
        for i = 1, 20 do
            -- The host bands already include attack and decay.
            local bh = h * (playing and clamp(spectrum[i], 0.06, 1) or 0.06)
            local color = i % 4 == 0 and AMBER or (i % 2 == 0 and MAGENTA or VIOLET)
            d.gradient(x + (i-1)*w/20, base - bh, w/25, bh, color, color, CYAN, CYAN)
        end
    end

    local function draw_logo_or_monogram(hash, name, x, y, w, h, color)
        local d = viui.draw
        if d.radio_logo(hash or name, name, x, y, w, h, WHITE) then return end
        local initials = ""
        for word in string.gmatch(name or "", "%a+") do
            initials ..= string.upper(string.sub(word, 1, 1))
            if #initials >= 2 then break end
        end
        if (not hash or hash == 0) and name == "FM" then initials = "FM" end
        local size = math.min(w, h)
        d.circle(x+w/2, y+h/2, size*0.46, rgba(color, 0.55), 1.4)
        d.font_text("cond", x+w/2, y+h/2-size*0.22, initials ~= "" and initials or "FM", size*0.36, color, 1)
    end

    local function draw_fm_dial(ctx, inner_x, hdr_y, dial_w, s, pos)
        local d, dt, hdr_h = viui.draw, ctx.time.dt, 54*s
        local n_st = #ctx.radio.stations
        local target_norm = n_st > 1 and pos and ((pos-1)/(n_st-1)) or 0
        d.rect(inner_x, hdr_y, dial_w, hdr_h, rgba({ 0.02, 0.03, 0.06 }, 0.9), 8 * s)
        d.outline(inner_x, hdr_y, dial_w, hdr_h, rgba(CYAN, 0.35), 8 * s, 1)
        local lerp_k = 1.0 - math.exp(-dt * 12.0)
        needle_norm = needle_norm + (target_norm - needle_norm) * lerp_k
        for i = 0, 20 do
            local tx = inner_x + 16 * s + (dial_w - 32 * s) * (i / 20)
            local tall = (i % 5 == 0)
            d.line(tx, hdr_y + (tall and 12 or 20) * s, tx, hdr_y + 31 * s,
                rgba(tall and CYAN or MUTED, tall and 0.72 or 0.32), tall and 1.5 or 1)
            if tall then
                local mhz = 87.5 + (108.0 - 87.5) * (i / 20)
                d.font_text("cond", tx, hdr_y + 35 * s, string.format("%.1f", mhz), 11 * s, rgba(CYAN, 0.78), 1)
            end
        end
        local nx = inner_x + 16 * s + (dial_w - 32 * s) * clamp(needle_norm, 0, 1)
        d.rect(nx - 2 * s, hdr_y + 6 * s, 4 * s, 27 * s, rgba(MAGENTA, 0.95), 2 * s)
        d.rect(nx - 6 * s, hdr_y + 3 * s, 12 * s, 5 * s, rgba(AMBER, 0.95), 2 * s)

    end

    local controls = {
        {"engine", "ENGINE", "engine_on"}, {"headlights", "HEADLIGHTS", "headlights"},
        {"indicators_left", "LEFT INDICATOR", "indicators_left"}, {"indicators_right", "RIGHT INDICATOR", "indicators_right"},
        {"hazards", "HAZARDS", "hazards"}, {"locks", "DOOR LOCKS", "locked"},
        {"close_doors", "CLOSE DOORS", "doors_open"}, {"roof", "ROOF", "roof_open"},
    }
    local control_focus = 1
    local function draw_vehicle_controls(ctx, x, y, w, s)
        local d, p, k, v = viui.draw, ctx.pointer, ctx.keys, ctx.vehicle
        local title = v.name ~= "" and v.name or "VEHICLE CONTROLS"
        d.font_text("cond", x+w/2, y, v.in_vehicle and title or "STANDBY", 26*s, WHITE, 1)
        if not v.in_vehicle then
            d.font_text("cond", x+w/2, y+54*s, "Enter a vehicle to use these controls", 18*s, MUTED, 1)
            return
        end
        if k.left or k.right then control_focus += control_focus % 2 == 1 and 1 or -1 end
        if k.up then control_focus = (control_focus - 3) % 8 + 1 end
        if k.down then control_focus = (control_focus + 1) % 8 + 1 end
        for i, spec in ipairs(controls) do
            local bx = x + ((i-1)%2)*(w/2 + 5*s)
            local by = y + (50 + 70*math.floor((i-1)/2))*s
            local bw = w/2 - 5*s
            local enabled = spec[1] ~= "roof" or v.is_convertible
            local hover = enabled and hit(p.x, p.y, bx, by, bw, 58*s)
            local active = v[spec[3]]
            local status = active and "ON" or "OFF"
            if spec[1] == "headlights" then
                status = active == 1 and "LOW" or (active == 2 and "HIGH" or "OFF")
                active = active > 0
            elseif spec[1] == "close_doors" or spec[1] == "roof" then
                status = active and "OPEN" or "CLOSED"
            end
            local col = enabled and (active and CYAN or WHITE) or MUTED
            d.rect(bx, by, bw, 58*s, hover and rgba(CYAN, 0.22) or CARD_BG, 8*s)
            d.outline(bx, by, bw, 58*s, i == control_focus and AMBER or rgba(col, 0.32), 8*s, 1.3*s)
            d.font_text("cond", bx+18*s, by+17*s, spec[2], 18*s, col, 0)
            d.font_text("cond", bx+bw-18*s, by+17*s, enabled and status or "N/A", 18*s, col, 2)
            if enabled and ((hover and p.left_pressed) or (k.enter and control_focus == i)) then
                control_focus = i
                viui.actions.vehicle_cmd(spec[1])
            end
        end
    end


    function on_render_vehicle_menu(ctx)
        local m = ctx.vehicle_menu
        if not m or not m.open then return false end
        dragging_seek, dragging_vol = false, false
        standalone = "radio"
        -- The host handles the native carousel strip. Episodes retain physical input.
        local d, v = viui.draw, m.viewport
        local sw, sh = ctx.screen.width, ctx.screen.height
        local s = math.min(sw / 1280, sh / 720)
        local gap = 10 * s
        local side = math.min(156 * s, math.min(v.x, sw - v.x - v.w) - 2 * gap)
        local function plate(x, y, w, h, color)
            d.rect(x, y, w, h, CHASSIS, 7*s)
            d.outline(x, y, w, h, rgba(color, 0.4), 7*s, s)
            d.rect(x + 9*s, y, w - 18*s, 2*s, rgba(color, 0.8), s)
        end
        viui.fonts.load("cond", "assets/NotoSans-CondensedMedium.ttf")
        local function label(cx, y, width, text, px, color)
            if not text or text == "" then return end
            local size = px * s
            local measured = d.font_measure("cond", text, size)
            if measured > width then size = size * width / measured end
            d.font_text("cond", cx, y, text, size, color, 1)
        end
        local function brackets(c)
            local length, stroke = 14*s, 2*s
            for _, dx in ipairs({-1, 1}) do
                for _, dy in ipairs({-1, 1}) do
                    local col = dx == dy and CYAN or MAGENTA
                    local x = dx < 0 and c.x - stroke or c.x + c.w
                    local y = dy < 0 and c.y - stroke or c.y + c.h
                    d.rect(x, dy < 0 and y or y - length + stroke, stroke, length, col, s)
                    d.rect(dx < 0 and x or x - length + stroke, y, length, stroke, col, s)
                end
            end
        end

        local bottom, cx = v.y + v.h, v.x + v.w/2
        d.outline(v.x - 4*s, v.y - 4*s, v.w + 8*s, v.h + 8*s, CHASSIS, 5*s, 6*s)
        d.rect(v.x, v.y - 6*s, v.w/2, 2*s, MAGENTA, s)
        d.rect(cx, v.y - 6*s, v.w/2, 2*s, CYAN, s)
        for _, c in ipairs(m.cells) do
            if c.visible then
                if not d.carousel_icon(c.id, c.x, c.y, c.w, c.h, 1) and c.centered then
                    label(cx, c.y + c.h/2 - 9*s, c.w - 6*s, m.title, 18, WHITE)
                end
                if c.centered then brackets(c) end
            end
        end

        local left = v.x - gap - side
        plate(left, v.y, side, v.h, CYAN)
        draw_eq_bars(ctx, m.spectrum, left + 10*s, bottom - 10*s, side - 20*s, v.h - 20*s)
        local choice = draw_deck_header(ctx, m.tab, v.x, bottom + gap, v.w, s, m.tab == "episodes")
        if choice then
            for i, mode in ipairs(modes) do
                if choice == mode[1] then viui.actions.vehicle_menu_tab(i - 1) end
            end
        end
        local right = v.x + v.w + gap
        for i, action in ipairs({m.primary_action, m.secondary_action}) do
            local col = i == 1 and MAGENTA or CYAN
            local y = v.y + v.h/2 - (m.secondary_action and 34 or 15)*s + (i-1)*38*s
            d.rect(right - 2*s, y - 2*s, side + 4*s, 34*s, rgba(col, 0.14), 10*s)
            if i == 1 and m.tab ~= "episodes" and ctx.pointer.left_pressed
                and hit(ctx.pointer.x, ctx.pointer.y, right, y, side, 30*s) then
                viui.actions.vehicle_menu_primary()
            end
            plate(right, y, side, 30*s, col)
            label(right + side/2, y + 6*s, side - 14*s, action, 16, col)
        end

        local y = bottom + gap + 42*s
        if m.tab == "radio" then
            draw_fm_dial(ctx, v.x, y, v.w, s, m.tuned_position or m.playing_position)
            y += 60*s
        end
        if m.tab == "episodes" then
            local row = math.min(32*s, (sh - y - 56*s) / #m.episodes)
            plate(v.x, y, v.w, 34*s + #m.episodes*row, MAGENTA)
            label(cx, y + 6*s, v.w, "EPISODES", 16, MAGENTA)
            for i, ep in ipairs(m.episodes) do
                local top = y + 30*s + (i-1)*row
                if ep.active then
                    d.rect(v.x + 5*s, top, v.w - 10*s, row, rgba(CYAN, 0.14), 4*s)
                    d.rect(v.x + 8*s, top + row/4, 3*s, row/2, CYAN, s)
                end
                label(cx, top + row/2 - 8*s, v.w - 34*s, ep.label, 16, ep.active and CYAN or WHITE)
            end
        else
            local tall = m.artist or m.progress
            plate(v.x, y, v.w, (tall and 91 or 66)*s, CYAN)
            label(cx, y + 6*s, v.w - 20*s, m.title, 22, WHITE)
            label(cx, y + 34*s, v.w - 20*s, m.detail, 17, CYAN)
            if m.progress then
                local bar, bx = v.w - 124*s, v.x + 62*s
                label(v.x + 31*s, y + 62*s, 54*s, m.elapsed, 14, MUTED)
                label(v.x + v.w - 31*s, y + 62*s, 54*s, m.duration, 14, MUTED)
                d.rect(bx, y + 68*s, bar, 4*s, CARD_BG, 2*s)
                d.rect(bx, y + 66*s, bar*m.progress, 8*s, rgba(MAGENTA, 0.22), 4*s)
                d.rect(bx, y + 68*s, bar*m.progress, 4*s, MAGENTA, 2*s)
                d.rect(bx + bar*m.progress - 2*s, y + 65*s, 4*s, 10*s, CYAN, s)
            elseif m.artist then
                label(cx, y + 60*s, v.w - 20*s, m.artist, 15, MUTED)
            end
        end
        local spec = m.metadata
        if spec then
            local x, top = sw - 282*s, sh - 210*s
            plate(x, top, 258*s, 100*s, MAGENTA)
            label(x + 129*s, top + 5*s, 240*s, spec.make, 14, MAGENTA)
            label(x + 129*s, top + 24*s, 240*s, spec.model, 17, WHITE)
            label(x + 66*s, top + 50*s, 116*s, spec.access_label, 14, MUTED)
            label(x + 192*s, top + 50*s, 116*s, spec.access_value, 14, CYAN)
            label(x + 66*s, top + 72*s, 116*s, spec.sell_label, 14, MUTED)
            label(x + 192*s, top + 72*s, 116*s, spec.sell_value, 14, AMBER)
        end
        return true
    end

    function on_render_radio(ctx)
        local r = ctx.radio
        if not r or not r.open then
            dragging_seek = false
            dragging_vol = false
            return false
        end

        viui.fonts.load("cond", "assets/NotoSans-CondensedMedium.ttf")
        local d = viui.draw
        local sw, sh = ctx.screen.width, ctx.screen.height
        local s = math.min(sw / 1280.0, sh / 720.0)

        local rw = math.min(sw - 64 * s, 940 * s)
        local rh = math.min(sh - 64 * s, 610 * s)
        local rx = (sw - rw) * 0.5
        local ry = (sh - rh) * 0.5
        local px, py = ctx.pointer.x, ctx.pointer.y
        local down = ctx.pointer.left_down
        local click = ctx.pointer.left_pressed
        local rclick = ctx.pointer.right_pressed
        local k = ctx.keys or {}

        if radio_session ~= r.session then
            radio_session = r.session
            standalone = "radio"
            dragging_seek, dragging_vol = false, false
        end
        if not down then
            dragging_seek = false
            dragging_vol = false
        end

        local stations = r.stations or {}
        local favs = r.favorites or {}
        local n_st = #stations
        local active_pos = 1
        for i, st in ipairs(stations) do
            if st.active then active_pos = i break end
        end
        if focus_idx > math.max(1, n_st) then focus_idx = math.max(1, n_st) end

        -- Full keyboard nav (Q/E tune, Arrows move/volume, Enter tune/pause, Esc close)
        if k.back then
            viui.actions.radio_close()
            return true
        end
        -- Subtle dim backdrop + glowing neon car-stereo chassis
        d.rect(0, 0, sw, sh, rgba({ 0.01, 0.015, 0.03 }, 0.52), 0)
        d.outline(rx - 3 * s, ry - 3 * s, rw + 6 * s, rh + 6 * s, rgba(CYAN, 0.18), 18 * s, 6 * s)
        d.rect(rx, ry, rw, rh, CHASSIS, 16 * s)
        d.outline(rx, ry, rw, rh, rgba(CYAN, 0.72), 16 * s, 1.8 * s)
        -- Top magenta-to-cyan neon accent rail
        d.gradient(rx + 18 * s, ry + 1 * s, rw - 36 * s, 3 * s, MAGENTA, CYAN, CYAN, MAGENTA)

        -- Subtle horizontal CRT scanlines
        for y = ry + 12 * s, ry + rh - 10 * s, 6 * s do
            d.line(rx + 12 * s, y, rx + rw - 12 * s, y, rgba(WHITE, 0.02), 1)
        end

        local pad = 22 * s
        local inner_x, inner_w = rx + pad, rw - pad * 2

        -- Header: FM Frequency Tuner Ribbon + Power LED + Close
        -- R cycles the deck from any tab. Q/E tune only when already on Radio.
        local tune = standalone == "radio" and not k.r
        if k.r or (not tune and (k.tab_prev or k.tab_next)) then
            local dir = k.tab_prev and -1 or 1
            for i, mode in ipairs(modes) do
                if mode[1] == standalone then
                    standalone = modes[(i - 1 + dir) % #modes + 1][1]
                    dragging_seek, dragging_vol = false, false
                    break
                end
            end
        end
        local choice = draw_deck_header(ctx, standalone, inner_x, ry + 14*s, inner_w, s)
        if choice and choice ~= standalone then
            standalone = choice
            dragging_seek, dragging_vol = false, false
        end
        local hdr_y, hdr_h = ry + 60 * s, 54 * s
        local pwr_w, close_w = 88 * s, 96 * s
        local close_x = inner_x + inner_w - close_w
        local pwr_x = close_x - pwr_w - 10 * s
        local dial_w = pwr_x - inner_x - 16 * s

        if standalone == "radio" then
            draw_fm_dial(ctx, inner_x, hdr_y, dial_w, s, r.radio_on and active_pos)
        else
            draw_eq_bars(ctx, r.spectrum, inner_x, hdr_y+48*s, dial_w, 42*s)
        end

        -- Power toggle pill
        local pwr_col = r.radio_on and CYAN or MUTED
        d.rect(pwr_x, hdr_y + 9 * s, pwr_w, 36 * s, rgba(pwr_col, r.radio_on and 0.22 or 0.08), 8 * s)
        d.outline(pwr_x, hdr_y + 9 * s, pwr_w, 36 * s, rgba(pwr_col, 0.8), 8 * s, 1.3)
        d.font_text("cond", pwr_x + pwr_w * 0.5, hdr_y + 16 * s, r.radio_on and "FM ON" or "FM OFF", 17 * s, pwr_col, 1)
        if click and hit(px, py, pwr_x, hdr_y + 9 * s, pwr_w, 36 * s) then
            viui.actions.radio_toggle()
        end

        -- Close button
        d.rect(close_x, hdr_y + 9 * s, close_w, 36 * s, rgba(CARD_BG, 0.9), 8 * s)
        d.outline(close_x, hdr_y + 9 * s, close_w, 36 * s, rgba(MAGENTA, 0.65), 8 * s, 1.2)
        d.font_text("cond", close_x + close_w * 0.5, hdr_y + 16 * s, "ESC CLOSE", 15 * s, WHITE, 1)
        if click and hit(px, py, close_x, hdr_y + 9 * s, close_w, 36 * s) then
            viui.actions.radio_close()
        end

        if standalone == "vehicle" then
            draw_vehicle_controls(ctx, inner_x, hdr_y+80*s, inner_w, s)
            return true
        elseif standalone == "on_demand" then
            local center = rx + rw/2
            local summary = r.radio_on and (r.now_playing ~= "" and r.now_playing or r.active_name) or "Playback off"
            d.push_clip(inner_x, hdr_y+92*s, inner_w, 150*s)
            d.font_text("cond", center, hdr_y+100*s, summary, 25*s, WHITE, 1)
            d.font_text("cond", center, hdr_y+142*s, (r.paused and "PAUSED   " or "") .. fmt_time(r.track_time_s) .. " / " .. fmt_time(r.track_duration_s), 18*s, CYAN, 1)
            d.pop_clip()
            d.font_text("cond", center, hdr_y+206*s, "Hold X in a vehicle to browse podcasts and episodes", 18*s, MUTED, 1)
            return true
        end

        if tune and k.tab_prev and n_st > 0 then
            local p = ((active_pos - 2) % n_st) + 1
            local st = stations[p]
            if st then viui.actions.radio_tune(st.hash, st.index) end
        elseif tune and k.tab_next and n_st > 0 then
            local p = (active_pos % n_st) + 1
            local st = stations[p]
            if st then viui.actions.radio_tune(st.hash, st.index) end
        end
        if k.up and n_st > 0 then focus_idx = math.max(1, focus_idx - 3) end
        if k.down and n_st > 0 then focus_idx = math.min(n_st, focus_idx + 3) end
        if k.left then viui.actions.radio_set_volume(clamp((r.volume or 0.5) - 0.05, 0, 1)) end
        if k.right then viui.actions.radio_set_volume(clamp((r.volume or 0.5) + 0.05, 0, 1)) end
        if k.enter then
            local st = stations[focus_idx]
            if st and not st.active then
                viui.actions.radio_tune(st.hash, st.index)
            else
                viui.actions.radio_pause_toggle()
            end
        end

        -- Now Playing + Station Logo + 20-bar Animated Neon Equalizer
        local np_y, np_h = hdr_y + hdr_h + 14 * s, 108 * s
        d.rect(inner_x, np_y, inner_w, np_h, rgba(CARD_BG, 0.92), 12 * s)
        d.outline(inner_x, np_y, inner_w, np_h, rgba(MAGENTA, 0.35), 12 * s, 1)

        local function station_tint(hash)
            local palette = { CYAN, MAGENTA, AMBER, VIOLET }
            local h = tonumber(hash) or 0
            return palette[(math.floor(math.abs(h)) % #palette) + 1]
        end
        local function draw_pin_icon(x, y, sz, active)
            local cx, cy = x + sz * 0.5, y + sz * 0.5
            local r = sz * 0.36
            local col = active and AMBER or rgba(MUTED, 0.55)
            if active then
                d.line(cx - r, cy, cx + r, cy, col, 2.2 * s)
                d.line(cx, cy - r, cx, cy + r, col, 2.2 * s)
                d.rect(cx - r * 0.55, cy - r * 0.55, r * 1.1, r * 1.1, col, 1.5 * s)
            else
                d.line(cx - r, cy, cx, cy - r, col, 1.3 * s)
                d.line(cx, cy - r, cx + r, cy, col, 1.3 * s)
                d.line(cx + r, cy, cx, cy + r, col, 1.3 * s)
                d.line(cx, cy + r, cx - r, cy, col, 1.3 * s)
            end
        end

        local logo_sz = 76 * s
        local logo_x, logo_y = inner_x + 16 * s, np_y + (np_h - logo_sz) * 0.5
        local hero_tint = r.radio_on and station_tint(r.active_hash) or CYAN
        d.circle(logo_x + logo_sz * 0.5, logo_y + logo_sz * 0.5, logo_sz * 0.5 + 3 * s, rgba(hero_tint, r.radio_on and 0.52 or 0.18), 2)
        draw_logo_or_monogram(r.radio_on and r.active_hash or 0, r.radio_on and r.active_name or "FM", logo_x, logo_y, logo_sz, logo_sz, hero_tint)

        local tx_x = logo_x + logo_sz + 18 * s
        local st_title = r.radio_on and (r.active_name ~= "" and r.active_name or "Tuned") or "Radio Standby"
        local np_line = r.paused and "[PAUSED]  " .. (r.now_playing or "") or (r.now_playing ~= "" and r.now_playing or (r.has_radio and "Select a station below" or "Step into a vehicle to tune live FM"))
        d.push_clip(tx_x, np_y, inner_x + inner_w - 270*s - tx_x, np_h)
        d.font_text("cond", tx_x, np_y + 18 * s, st_title, 28 * s, WHITE, 0)
        d.font_text("cond", tx_x, np_y + 54 * s, np_line, 18 * s, r.radio_on and CYAN or MUTED, 0)

        d.pop_clip()
        draw_eq_bars(ctx, r.spectrum, inner_x + inner_w - 258*s, np_y + np_h - 18*s, 240*s, 68*s)

        -- Transport + Track Scrubber + Volume Slider
        local tr_y, tr_h = np_y + np_h + 12 * s, 54 * s
        local btn_specs = {
            { label = "PREV",    w = 62 * s, fn = function() viui.actions.radio_prev_track() end },
            { label = "RST",     w = 54 * s, fn = function() viui.actions.radio_restart_track() end },
            { label = r.paused and "PLAY" or "PAUSE", w = 78 * s, fn = function() viui.actions.radio_pause_toggle() end },
            { label = "NEXT",    w = 62 * s, fn = function() viui.actions.radio_next_track() end },
        }
        local bx = inner_x
        for _, b in ipairs(btn_specs) do
            local hov = hit(px, py, bx, tr_y + 8 * s, b.w, 36 * s)
            d.rect(bx, tr_y + 8 * s, b.w, 36 * s, rgba(hov and CYAN or CARD_BG, hov and 0.26 or 0.9), 8 * s)
            d.outline(bx, tr_y + 8 * s, b.w, 36 * s, rgba(hov and CYAN or MUTED, 0.65), 8 * s, 1.1)
            d.font_text("cond", bx + b.w * 0.5, tr_y + 15 * s, b.label, 15 * s, WHITE, 1)
            if click and hov then b.fn() end
            bx = bx + b.w + 8 * s
        end

        local vol_w = 190 * s
        local vol_x = inner_x + inner_w - vol_w
        local seek_x = bx + 12 * s
        local seek_w = math.max(120 * s, vol_x - seek_x - 22 * s)
        local dur = r.track_duration_s or 0
        local cur_t = r.track_time_s or 0
        local seek_frac = (dur > 1.0) and clamp(cur_t / dur, 0, 1) or 0.0
        d.font_text("cond", seek_x, tr_y + 4 * s, fmt_time(cur_t) .. " / " .. fmt_time(dur), 13 * s, MUTED, 0)
        local bar_y, bar_h = tr_y + 28 * s, 8 * s
        d.rect(seek_x, bar_y, seek_w, bar_h, rgba(WHITE, 0.14), 4 * s)
        if seek_frac > 0 then
            d.gradient(seek_x, bar_y, seek_w * seek_frac, bar_h, MAGENTA, CYAN, CYAN, MAGENTA)
        end
        if dur > 1.0 and ((click and hit(px, py, seek_x, bar_y - 8 * s, seek_w, bar_h + 16 * s)) or dragging_seek) then
            dragging_seek = true
            local f = clamp((px - seek_x) / seek_w, 0, 1)
            viui.actions.radio_seek(f * dur)
        end

        -- Volume slider
        local vol = clamp(r.volume or 0, 0, 1)
        d.font_text("cond", vol_x, tr_y + 4 * s, string.format("VOL  %d%%", math.floor(vol * 100 + 0.5)), 13 * s, AMBER, 0)
        d.rect(vol_x, bar_y, vol_w, bar_h, rgba(WHITE, 0.14), 4 * s)
        if vol > 0 then
            d.gradient(vol_x, bar_y, vol_w * vol, bar_h, CYAN, AMBER, AMBER, CYAN)
        end
        if (click and hit(px, py, vol_x, bar_y - 8 * s, vol_w, bar_h + 16 * s)) or dragging_vol then
            dragging_vol = true
            viui.actions.radio_set_volume(clamp((px - vol_x) / vol_w, 0, 1))
        end

        -- Favorites Presets Strip (1..6)
        local fav_y = tr_y + tr_h + 12 * s
        d.font_text("cond", inner_x, fav_y, "PRESETS", 14 * s, MAGENTA, 0)
        local f_gap = 8 * s
        local fw = (inner_w - f_gap * 5) / 6
        for i = 1, 6 do
            local fx = inner_x + (i - 1) * (fw + f_gap)
            local fy = fav_y + 20 * s
            local fav = favs[i]
            local active = fav and fav.active
            d.rect(fx, fy, fw, 38 * s, rgba(active and MAGENTA or CARD_BG, active and 0.25 or 0.78), 7 * s)
            d.outline(fx, fy, fw, 38 * s, rgba(active and MAGENTA or (fav and AMBER or MUTED), fav and 0.65 or 0.25), 7 * s, 1)
            local lbl = fav and string.format("%d  %s", i, fav.name) or string.format("%d  —", i)
            local size = 14*s * math.min(1, (fw - 18*s) / math.max(1, d.font_measure("cond", lbl, 14*s)))
            d.font_text("cond", fx + 9*s, fy + (38*s - size)/2, lbl, size, fav and WHITE or MUTED, 0)
            if fav and click and hit(px, py, fx, fy, fw, 38 * s) then
                viui.actions.radio_tune(fav.hash, nil)
            end
        end

        -- All Stations Grid (3 columns, scrollable, vector pin toggle)
        local grid_y = fav_y + 82 * s
        local grid_h = (ry + rh - 34 * s) - grid_y
        local cols = 3
        local cell_h, c_gap = 50 * s, 8 * s
        local cell_w = (inner_w - c_gap * (cols - 1)) / cols
        local visible_rows = math.max(1, math.floor((grid_h + c_gap) / (cell_h + c_gap)))
        local total_rows = math.ceil(n_st / cols)
        local max_scroll = math.max(0, total_rows - visible_rows)
        scroll_row = clamp(scroll_row, 0, max_scroll)
        if k.up or k.down then
            local row = math.floor((focus_idx - 1) / cols)
            scroll_row = clamp(scroll_row, math.max(0, row - visible_rows + 1), row)
        end
        if (ctx.pointer.wheel or 0) ~= 0 and hit(px, py, inner_x, grid_y, inner_w, grid_h) then
            scroll_row = clamp(scroll_row + (ctx.pointer.wheel < 0 and 1 or -1), 0, max_scroll)
        end
        d.font_text("cond", inner_x, grid_y - 18 * s, string.format("STATIONS (%d)   ·   Q/E TUNE   ·   PIN / RIGHT-CLICK FAVORITE", n_st), 13 * s, MUTED, 0)

        for slot = 0, visible_rows * cols - 1 do
            local idx = scroll_row * cols + slot + 1
            local st = stations[idx]
            if not st then break end
            local col_i = slot % cols
            local row_i = math.floor(slot / cols)
            local cx = inner_x + col_i * (cell_w + c_gap)
            local cy = grid_y + row_i * (cell_h + c_gap)
            local hov = hit(px, py, cx, cy, cell_w, cell_h)
            local focused = (idx == focus_idx)
            local active = st.active
            local border = active and CYAN or (focused and AMBER or (hov and WHITE or MUTED))
            d.rect(cx, cy, cell_w, cell_h, rgba(active and CYAN or CARD_BG, active and 0.18 or (hov and 0.96 or 0.80)), 8 * s)
            d.outline(cx, cy, cell_w, cell_h, rgba(border, (active or focused or hov) and 0.85 or 0.25), 8 * s, active and 1.6 or 1)
            draw_logo_or_monogram(st.hash, st.name, cx + 8*s, cy + 7*s, 36*s, 36*s, station_tint(st.hash))
            local size = 16*s * math.min(1, (cell_w - 91*s) / math.max(1, d.font_measure("cond", st.name, 16*s)))
            d.font_text("cond", cx + 52*s, cy + (cell_h - size)/2, st.name, size, active and CYAN or WHITE, 0)
            local pin_x = cx + cell_w - 30 * s
            draw_pin_icon(pin_x, cy + (cell_h - 20 * s) * 0.5, 20 * s, st.favorite)
            if click and hit(px, py, pin_x - 4 * s, cy, 32 * s, cell_h) or (rclick and hov) then
                viui.actions.radio_toggle_favorite(st.hash)
            elseif click and hov then
                focus_idx = idx
                viui.actions.radio_tune(st.hash, st.index)
            end
        end

        d.font_text("cond", inner_x, ry + rh - 24 * s, "Q / E: Station   ·   Arrows: Navigate / Volume   ·   Enter: Tune / Pause   ·   Esc: Close", 13 * s, MUTED, 0)
        return true
    end
end
