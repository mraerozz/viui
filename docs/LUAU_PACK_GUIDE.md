# Luau Pack Authoring Guide

Every VIUI theme pack is a single folder — either dropped into `~/.local/share/PengVIn/mods/.pengvin/data/viui/packs/<pack-id>/` for local authoring, or distributed as a standalone `requires = ["viui"]` PengVIn addon mod (see `addons/viui-pack-template/`) that emits `viui:register_pack_dir` over the event bus. Save any edit to `ui.luau`, `theme.toml`, or `layout.toml` and VIUI hot-reloads it live on the next frame with zero restart.

## Pack Folder Structure

```text
packs/my-pack/
├── pack.toml        # Pack id, name, author, version, description
├── theme.toml       # Colors, corner radius, minimap_frame, fonts
├── layout.toml      # Default independent HUD widget rects
├── ui.luau          # Optional Luau hooks (override any subset of screens)
└── assets/          # Optional PNGs, TTF/OTF fonts, icons.svg, radio/logos.svg
```

### Minimal `pack.toml`

```toml
id = "my-pack"
name = "My Custom Pack"
author = "you"
version = "0.1.0"
description = "Starter custom UI pack."
```

---

## Lifecycle & Render Hooks

Define any subset of these global functions in `ui.luau`. Return `true` if your hook drew the screen (replacing the built-in Rust/Stock view), or `false` to fall back cleanly to Stock UI.

| Hook | Purpose |
|---|---|
| `on_render_hud(ctx)` | Gameplay HUD widgets (`hud_health`, `hud_armor`, `hud_focus`, `hud_stamina`, `hud_wanted`, `hud_money`, `hud_weapon`) |
| `on_render_minimap(ctx)` | Custom minimap border/frame around `ctx.minimap.rect` |
| `on_render_prompts(ctx)` | In-world interaction prompts bar |
| `on_render_wheel(ctx)` | Weapon / Item / Trunk selector (`on_render_weapon_panel` alias also used by `survival-cross`) |
| `on_render_radio(ctx)` | Custom Radio interface (`F10`) |
| `on_render_transition(ctx)` | Seamless fullscreen transition curtain between menu screens |
| `on_render_pause(ctx)` | ESC Pause root / Command Hub |
| `on_render_game(ctx)` | Native Game subdrawer fallback |
| `on_render_settings(ctx)` | Settings menu (tabs, rows, sliders, enums, control map) |
| `on_render_pengvin(ctx)` | PengVIn configuration menu |
| `on_render_help(ctx)` | Help categories & rich inline `help.runs` reader |
| `on_render_saveload(ctx)` | Save / Load slot list & confirmation modal |
| `on_render_alert(ctx)` | Modal alert / confirmation dialog |
| `on_render_photo(ctx)` | Photo Studio rail & sliders |

---

## Core `ctx` Tables

Every hook receives a readonly `ctx` table containing:
- `ctx.screen`: `{ width, height }`
- `ctx.time`: `{ dt, frame, now_ms }`
- `ctx.pointer`: `{ x, y, left_down, left_pressed, left_released, right_pressed, wheel }`
- `ctx.keys`: per-frame key-down edges (cleared after each frame):
  `{ up, down, left, right, enter, back, tab_prev, tab_next, delete, r, f8 }`
- `ctx.theme`: resolved pack colors, `corner_radius`, `minimap_frame`
- `ctx.layout`: individual widget rects (`hud_health`, `hud_armor`, `hud_focus`, `hud_stamina`, `hud_wanted`, `hud_money`, `hud_weapon`, `hud_prompts`, `minimap`, `radio_panel`)
- `ctx.hud`: `{ ready, gameplay_active, mode, health, max_health, armor, stamina, max_stamina, focus, focus_active, show_health, show_armor, show_focus, show_stamina, show_vitals, show_weapon, active_weapon, weapon_icon, ammo_loaded, ammo_total, cash, bank, wanted_level }`
- `ctx.player`: `{ on_screen, screen_x, screen_y }`
- `ctx.radio` (in `on_render_radio`):
  `{ open, has_radio, radio_on, paused, active_index, active_hash, active_name, now_playing, volume, track_time_s, track_duration_s, track_sound_hash, rect = { x, y, w, h }, stations = { { index, hash, name, active, favorite } }, favorites = { { hash, name, active } } }`

---

## Drawing API (`viui.draw`)

- **Shapes:** `d.rect(x, y, w, h, col, r)`, `d.outline(x, y, w, h, col, r, thickness)`, `d.line(x1, y1, x2, y2, col, thickness)`, `d.circle(cx, cy, r, col, thickness)`, `d.triangle(x1, y1, x2, y2, x3, y3, col)`, `d.sector(cx, cy, ri, ro, a0, a1, col)`, `d.gradient(x, y, w, h, tl, tr, br, bl)`
- **Clip & State:** `d.push_clip(x, y, w, h)` / `d.pop_clip()`
- **Typography:** `viui.fonts.load(alias, "assets/font.ttf")`, `d.font_text(alias, x, y, text, px, col, align)`, `d.font_measure(alias, text, px)` (`align`: `0`=left, `1`=center, `2`=right)
- **Images & Textures:**
  - `d.image(rel_path, x, y, w, h, tint) -> bool`
  - `d.image_uv(rel_path, x, y, w, h, u0, v0, u1, v1, tint) -> bool`
  - `d.image_3slice(...)` — crisp stretched brush/banner rows
- **Icons & Native Artwork:**
  - `d.icon(icon_id, x, y, w, h, tint) -> bool` (pack `assets/icons.svg` overrides built-in Help symbols)
  - `d.radio_logo(hash, name, x, y, w, h, tint) -> bool` (renders station logo from `assets/radio/logos.svg` or PNG)
  - `d.wheel_icon(slot_idx, x, y, w, h, alpha) -> bool` (anchors native weapon/item artwork)
  - `d.medicine_icon(med_idx, x, y, w, h, alpha) -> bool` (anchors native medicine artwork)

---

## Validated Actions (`viui.actions`)

- **Pause / Global:** `pause_resume()`, `pause_nav(target)`, `pause_row(idx)`, `open_editor()`, `next_pack()`, `select_pack(id)`, `toggle_replace_esc()`, `toggle_custom_settings()`, `toggle_replace_wheel()`, `cycle_modular_hud()`
- **Submenu Back:** `settings_back()`, `help_back()`, `saveload_back()`
- **Settings / PengVIn:** `settings_select_tab(idx)`, `settings_toggle_stock()`, `settings_restore_defaults()`, row mutation helpers
- **Wheel:** `select_wheel_slot(idx)`, `activate_wheel_slot(idx)`, `cycle_wheel_slot(dir)`, `use_health()`, `use_boost()`
- **Radio:** `radio_tune(hash, index?)`, `radio_toggle()`, `radio_pause_toggle()`, `radio_prev_track()`, `radio_next_track()`, `radio_restart_track()`, `radio_seek(secs)`, `radio_set_volume(vol)`, `radio_toggle_favorite(hash)`, `radio_close()`

---

## Minimal Starter `ui.luau`

```lua
local function rgba(r, g, b, a) return { r, g, b, a } end

function on_render_radio(ctx)
    local r = ctx.radio
    if not r or not r.open then return false end
    local d = viui.draw
    local rx, ry, rw, rh = r.rect.x, r.rect.y, r.rect.w, r.rect.h

    d.rect(rx, ry, rw, rh, rgba(0.04, 0.05, 0.09, 0.94), 12)
    d.outline(rx, ry, rw, rh, rgba(0.0, 0.94, 1.0, 0.75), 12, 1.5)
    d.radio_logo(r.active_hash, r.active_name, rx + 20, ry + 20, 64, 64, rgba(1, 1, 1, 1))
    d.font_text("sans", rx + 100, ry + 26, r.active_name or "Radio Off", 24, rgba(1, 1, 1, 1), 0)
    d.font_text("sans", rx + 100, ry + 56, r.now_playing or "", 16, rgba(0.0, 0.94, 1.0, 0.9), 0)

    if ctx.keys and ctx.keys.back then
        viui.actions.radio_close()
    elseif ctx.keys and ctx.keys.tab_next then
        viui.actions.radio_next_track()
    end
    return true
end
```

### Tip: Prewarming & Performance
Keep custom PNGs inside `assets/` and avoid allocating large tables inside render loops. VIUI automatically prewarms pack PNGs, bundled fonts, SVG icons, and sliced/UV canvas assets incrementally during idle gameplay frames before menus open.

## Song favorites and playlists

The radio snapshot and all nested rows and arrays are frozen. Song favorites live in
`radio_library.toml` (version 1) alongside the independent station favorites file.

| Field on `ctx.radio` | Contents |
| --- | --- |
| `current_track` | `{ id, station_hash, category_hash, track_sound_hash, title, artist, duration_s, is_favorite }`. The ID is nil until the playing station and locked media agree with the live sound. |
| `song_favorites` | Ordered track rows with the same fields. Unresolved IDs keep their place. |
| `playlists` | Ordered rows with `id`, `name`, `shuffle`, `track_ids` and `["repeat"]`. Use brackets because `repeat` is a Luau keyword. Duplicate song IDs are allowed. |
| `playlist_id`, `playlist_position` | Active list ID and last confirmed 1-based position. Either can be nil. The position changes only after the requested media clock advances. |
| `playback_state` | `idle`, `tuning`, `reconstructing`, `playing` or `failed`. |

Use opaque IDs from the snapshot. All positions are 1-based integers. Names must contain
visible text and fit in 96 UTF-8 bytes. IDs are limited to 64 bytes. Invalid requests
are discarded. Return literal `true` from the render hook to submit actions.
Read a newly created playlist's ID from a later snapshot.

| Function on `viui.actions` | Effect |
| --- | --- |
| `radio_toggle_song_favorite()` | Toggle the verified current song. |
| `radio_play_song(track_id)` | Play a known or current song once. |
| `radio_playlist_create(name)`, `radio_playlist_rename(id, name)` | Create or rename a list. |
| `radio_playlist_add(id, track_id)` | Append a known or current song. |
| `radio_playlist_remove(id, position)`, `radio_playlist_move(id, from, to)` | Remove or move one occurrence. Removing the playing entry ends playlist control. |
| `radio_playlist_play(id, position)`, `radio_playlist_stop()` | Start at a position or release playback control while leaving the radio on. |
| `radio_playlist_repeat(mode)`, `radio_playlist_shuffle(enabled)` | Set the active list's repeat mode (`"off"`, `"one"`, `"all"`) or boolean shuffle flag. |

With the vehicle radio on, `radio_prev_track()` and `radio_next_track()` navigate
the active playlist. Closing F10 leaves it running. Manual tuning, powering off,
leaving the vehicle or disabling VIUI releases control. Missing tracks are skipped
within one pass and remain saved.
