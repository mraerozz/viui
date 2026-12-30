# VIUI — 5-Minute Luau Modding Cookbook

Every UI screen in VIUI can be redesigned in **hot-reloadable Luau** — zero C++, zero Rust, zero reverse engineering, and zero game restarts. Save `ui.luau` while the game is running and VIUI reloads your changes automatically.

---

## Recipe 1: Build a Minimalist Per-Meter Corner HUD in 30 Lines

Save this as `~/.local/share/PengVIn/mods/viui/data/viui/packs/my-hud/ui.luau` (with a `pack.toml` next to it) or copy `addons/viui-pack-template/`.

```lua
function on_render_hud(ctx)
    local h = ctx.hud
    if not h or not h.ready or not h.gameplay_active then
        return false
    end

    -- Per-meter dynamic flags: only show what actually changed or is active!
    local always = (h.mode == "Always" or h.mode == "always")
    local bars = {}
    if always or h.show_health  then bars[#bars+1] = { "HP",  h.health / math.max(1, h.max_health), {0.43, 0.73, 0.55, 0.96} } end
    if always or h.show_armor   then bars[#bars+1] = { "ARM", h.armor / 100.0,                      {0.49, 0.69, 0.84, 0.96} } end
    if always or h.show_focus   then bars[#bars+1] = { "FOC", h.focus / 100.0,                      {0.90, 0.68, 0.30, 0.96} } end
    if always or h.show_stamina then bars[#bars+1] = { "STM", h.stamina / math.max(1, h.max_stamina),{0.94, 0.92, 0.90, 0.96} } end
    if #bars == 0 then return true end

    local d = viui.draw
    local sw, sh = ctx.screen.width, ctx.screen.height
    local x, y, w, bh, gap = sw * 0.205, sh * 0.945, 180, 12, 4

    for i = #bars, 1, -1 do
        local label, frac, col = bars[i][1], math.max(0, math.min(1, bars[i][2])), bars[i][3]
        y = y - bh
        d.rect(x, y, w, bh, {0.06, 0.06, 0.05, 0.86}, 2)
        if frac > 0 then d.rect(x + 1, y + 1, (w - 2) * frac, bh - 2, col, 1) end
        d.text(x - 38, y - 1, label, 0.58, {0.94, 0.92, 0.90, 0.95}, 0)
        y = y - gap
    end
    return true
end
```

---

## Recipe 2: Replace the Weapon Wheel with Your Own Layout

Return `true` from `on_render_wheel(ctx)` to take over rendering the live `HUD_QUICK_SELECT` snapshot (slots `1..8`, medicine `1..2`, active tab, cycle counts, and verified actions):

```lua
viui.config.set_wheel_fx(1.0, false, true) -- real-time speed, no blur, free cursor

function on_render_wheel(ctx)
    local w = ctx.wheel
    if not w or not w.open then return false end
    local d = viui.draw
    local x, y = ctx.screen.width * 0.72, ctx.screen.height * 0.30

    for i = 1, 8 do
        local slot = w.slots and w.slots[i]
        if slot and slot.occupied then
            local sel = (w.selected_slot == i)
            local rw, rh = 200, 32
            local ry = y + (i - 1) * 38
            d.rect(x, ry, rw, rh, sel and {0.84, 0.69, 0.42, 0.90} or {0.07, 0.07, 0.06, 0.85}, 2)
            d.text(x + 10, ry + 7, slot.item_name ~= "" and slot.item_name or ("Slot " .. i), 0.62,
                sel and {0.06, 0.06, 0.05, 1.0} or {0.94, 0.92, 0.90, 0.95}, 0)
            if ctx.pointer.left_pressed and ctx.pointer.x >= x and ctx.pointer.x <= x + rw
                and ctx.pointer.y >= ry and ctx.pointer.y <= ry + rh then
                viui.actions.activate_wheel_slot(i)
            end
        end
    end
    return true
end
```

---

## Recipe 3: Theme Any Screen with Custom Fonts & SVG Atlases

Drop a `.ttf`/`.otf` font or SVG sheet into `packs/<id>/assets/` and point `theme.toml` at it:

```toml
accent = "#4BC4D5"
surface_bg = "#111110E8"
corner_radius = 2.0
font_file = "MyFont-Medium.ttf"
icon_atlas_file = "assets/icons.svg"
radio_logo_atlas = "assets/radio/logos.svg"

[minimap_frame]
style = "brackets"
thickness = 2.0
padding = 3.0
corner_length = 22.0
accent_ticks = true
```

VIUI enforces canonical path containment inside `assets/` and hot-reloads whenever you save `theme.toml`, `layout.toml`, `ui.luau`, or any referenced SVG/font file.

---

## Recipe 4: Ship Your UI Pack as a Standalone `requires = ["viui"]` Mod

Copy `addons/viui-pack-template/` from this repository:

1. Rename the folder, crate name in `Cargo.toml`, and `PLUGIN_ID` in `src/lib.rs`.
2. Edit `mod.toml` (`requires = ["viui"]`, `library = "libyour_pack.so"`, keep `enabled = false` in git).
3. Put your `pack.toml`, `theme.toml`, `layout.toml`, `ui.luau`, and `assets/` inside `packs/<your-pack-id>/`.
4. Build offline with pure Rust (`pengvin-mod` only — zero external crates.io dependencies):
   ```bash
   cargo build --profile release --locked --manifest-path addons/<your-pack>/Cargo.toml
   ```
5. Users install your addon mod alongside VIUI and pick your pack immediately inside Pause or `Shift+F8`!

## Build a mix from the radio panel

Call this helper inside your existing `on_render_radio(ctx)` before returning
`true`. Draw `ctx.radio.current_track.title`, `playlist_position` and
`playback_state` in your panel. Press R to favorite the current song, Right
to create the first playlist, then Right again to append the newest favorite.
Enter starts playback. Later presses of Right can add the same song again.

```luau
local function mixKeys(ctx)
    local r, k, a = ctx.radio, ctx.keys, viui.actions
    local p = r.playlists[1]
    local song = r.song_favorites[#r.song_favorites]
    if k.back then
        a.radio_close()
    elseif k.r and r.current_track.id then
        a.radio_toggle_song_favorite()
    elseif k.right and not p then
        a.radio_playlist_create("Road mix")
    elseif k.right and song then
        a.radio_playlist_add(p.id, song.id)
    elseif k.enter and p and #p.track_ids > 0 then
        a.radio_playlist_play(p.id, 1)
    elseif k.up and p and r.playlist_id == p.id then
        a.radio_playlist_shuffle(not p.shuffle)
    elseif k.down and p and r.playlist_id == p.id then
        a.radio_playlist_repeat(p["repeat"] == "all" and "off" or "all")
    elseif k.delete then
        a.radio_playlist_stop()
    end
end
```

Use Up to toggle shuffle and Down to toggle repeat-all on the active mix.
Delete releases playlist control. Back closes the panel and keeps the mix playing.
