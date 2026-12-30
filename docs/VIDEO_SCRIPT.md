# VIUI Showcase Video Script (`1440p60` · ~95s)

A crisp, public-ready scene-by-scene script highlighting every major feature of **VIUI** (Custom UI Framework & Luau Theme Engine for PengVIn).

## Recording Setup
- **Resolution & Frame Rate:** `2560×1440` @ `60fps` (windowed on `DP-3`, `audio.mute=false`).
- **Audio:** Capture system desktop audio (`48 kHz` stereo) + optional voiceover.
- **Automation:** Once recording starts, run:
  ```bash
  python3 ~/.gemini/antigravity-cli/brain/65b986e1-ba87-4624-9895-b7b75ac07c9e/scratch/run_showcase_choreography.py
  ```

---

## Scene Breakdown

### Scene 1 — Opening & Dynamic HUD (`0:00 – 0:12`)
- **Visual:** Live gameplay with the built-in **Coastal Wayfinding** (`editorial`) Stock UI and dynamic per-meter vitals bars (`HP`, `ARM`, `FOC`, `STM`) flush right of the minimap.
- **On-Screen Title:** `VIUI — PC-Native UI Framework & Luau Theme Engine`
- **Caption / VO:** *"Meet VIUI: a standalone PC-native UI framework and hot-reloadable Luau theme engine. Every HUD bar, menu, wheel, and radio deck can be redesigned completely."*

### Scene 2 — Weapon `+` Cross (`0:12 – 0:26`)
- **Visual:** Hold `Tab` to open the translucent 4-arm **Survival Cross** weapon selector. Highlight the sidearm slot showing **real native weapon artwork** and prominent **`Girardi ES9`** label + `[E] SWAP WEAPON` / `[R] ITEMS` prompts. Cycle slots smoothly.
- **Caption / VO:** *"Custom weapon and item selectors bind 1:1 to the native quick-select scene—real weapon artwork, live ammo counts, and weapon names with zero guesswork."*

### Scene 3 — Shift+F8 Studio & 4 Independent Vitals Bars (`0:26 – 0:42`)
- **Visual:** Switch briefly to `vice-midnight` (Stock VIUI), press `Shift+F8` to open **VIUI Studio**, and move `hud_health` independently away from `hud_armor`, `hud_focus`, and `hud_stamina`. Reset layout.
- **Caption / VO:** *"Open VIUI Studio anytime with Shift+F8. Health, Armor, Focus, and Stamina are four completely independent widgets—drag, scale, restyle, or save directly into a theme pack."*

### Scene 4 — Ink & Blade Menus + `[Q]`/`[E]` Keyboard Nav (`0:42 – 1:02`)
- **Visual:** Open `ESC` Pause Menu with the standalone **`viui-pack-ink-blade`** addon active: organic torn-paper brush rows, crimson diamond hanko seal (`SESSION DOSSIER`), right-panel preview synced to the selected row. Switch smoothly through `Game`, `Help`, and `Settings -> Controls` using `[Q]` / `[E]` and arrow keys.
- **Caption / VO:** *"Full custom ESC, Game, Help, Save/Load, Photo Studio, and Settings menus run entirely locally—instant tab switching, full `[Q]`/`[E]` and Arrow keyboard navigation, and zero vanilla UI flicker."*

### Scene 5 — PC Radio Deck (`1:02 – 1:18`)
- **Visual:** Open the built-in **Coastal Wayfinding** PC Radio Deck (`F10`) showing unboxed station rows, logos, pin toggles, and diamond Volume slider.
- **Caption / VO:** *"Clean mouse-and-keyboard radio control out of the box—plus a full `on_render_radio` Luau hook so addon creators can design completely custom radio interfaces."*

### Scene 6 — Live Theme Hot-Swap & Stock `Game` Menu (`1:18 – 1:32`)
- **Visual:** Press `R` / switch from `ink-blade` to `editorial` (Coastal Wayfinding) live without restarting, open Stock Pause, and click **`Game`** to show the built-in local Stock `Game` menu (Save / Load / New Game cards, zero vanilla bounce).
- **Caption / VO:** *"Swap between standalone addon packs and the built-in Coastal Wayfinding core live with zero restarts."*

### Scene 7 — Outro & Pack Authoring (`1:32 – 1:38`)
- **Visual:** Return to live gameplay HUD with clean fade.
- **On-Screen Text:** `VIUI v0.3.0  ·  Write Your Own Addon in Luau  ·  docs/LUAU_COOKBOOK.md`
- **Caption / VO:** *"Build and share your own UI addon mods in pure Luau—check the cookbook and starter template to create yours today."*
