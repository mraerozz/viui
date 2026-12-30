-- VIUI Starter Luau Pack Template
-- Edit and save this file while the game is running: VIUI hot-reloads automatically!

local function rgba(hex_r, hex_g, hex_b, a)
    return { hex_r, hex_g, hex_b, a or 1.0 }
end

-- Minimal per-meter dynamic HUD example: draws only the bars that are currently active.
function on_render_hud(ctx)
    local h = ctx.hud
    if not h or not h.ready or not h.gameplay_active then
        return false
    end
    local show_any = h.show_health or h.show_armor or h.show_focus or h.show_stamina
    if (h.mode == "Dynamic" or h.mode == "dynamic") and not show_any then
        return true
    end

    local d = viui.draw
    local sw, sh = ctx.screen.width, ctx.screen.height
    local x = sw * 0.205
    local bar_w = 180
    local bar_h = 12
    local gap = 5
    local y = sh * 0.945 - bar_h

    local function draw_bar(label, frac, color)
        d.rect(x, y, bar_w, bar_h, rgba(0.06, 0.06, 0.05, 0.85), 2)
        if frac > 0 then
            d.rect(x + 1, y + 1, (bar_w - 2) * math.max(0, math.min(1, frac)), bar_h - 2, color, 1)
        end
        d.text(x - 38, y - 1, label, 0.58, rgba(0.94, 0.92, 0.90, 0.95), 0)
        y = y - bar_h - gap
    end

    local always = (h.mode == "Always" or h.mode == "always")
    if always or h.show_stamina then
        draw_bar("STM", h.stamina / math.max(1, h.max_stamina), rgba(0.94, 0.92, 0.90, 0.95))
    end
    if always or h.show_focus then
        draw_bar("FOC", h.focus / 100.0, rgba(0.90, 0.68, 0.30, 0.95))
    end
    if always or h.show_armor then
        draw_bar("ARM", h.armor / 100.0, rgba(0.49, 0.69, 0.84, 0.95))
    end
    if always or h.show_health then
        draw_bar("HP", h.health / math.max(1, h.max_health), rgba(0.43, 0.73, 0.55, 0.95))
    end
    return true
end
