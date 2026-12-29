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
- **Visual:** Live gameplay with the **VIUI Showcase (All-in-One)** pack active. Curved Survival Cross health/armor/stamina arc + rounded `VignetteMask` minimap frame.
- **On-Screen Title:** `VIUI — Full UI & Luau Theme Engine`
- **Caption / VO:** *"Meet VIUI: a standalone, zero-dependency UI replacement framework and sandboxed Luau theme engine. Every HUD bar, menu, wheel, and radio deck can be redesigned completely."*

### Scene 2 — Weapon `+` Cross (`0:12 – 0:26`)
- **Visual:** Hold `Tab` to open the translucent 4-arm **Survival Cross** weapon selector. Highlight the sidearm slot showing **real native weapon artwork** and prominent **`Girardi ES9`** label + `[E] SWAP WEAPON` / `[R] ITEMS` prompts. Cycle slots smoothly.
- **Caption / VO:** *"Custom weapon and item selectors bind 1:1 to the native quick-select scene—real weapon artwork, live ammo counts, and weapon names with zero guesswork."*

### Scene 3 — Shift+F8 Studio & 4 Independent Vitals Bars (`0:26 – 0:42`)
- **Visual:** Switch briefly to `vice-midnight` (Stock VIUI), press `Shift+F8` to open **VIUI Studio**, and move `hud_health` independently away from `hud_armor`, `hud_focus`, and `hud_stamina`. Reset layout.
- **Caption / VO:** *"Open VIUI Studio anytime with Shift+F8. Health, Armor, Focus, and Stamina are four completely independent widgets—drag, scale, restyle, or save directly into a theme pack."*

### Scene 4 — Ink & Blade Menus + `[Q]`/`[E]` Keyboard Nav (`0:42 – 1:02`)
- **Visual:** Open `ESC` Pause Menu under `viui-showcase`: organic torn-paper brush rows, crimson diamond hanko seal (`SESSION DOSSIER`), right-panel preview synced to the selected row. Switch smoothly through `Game`, `Help`, and `Settings -> Controls` using `[Q]` / `[E]` and arrow keys.
- **Caption / VO:** *"Full custom ESC, Game, Help, Save/Load, Photo Studio, and Settings menus run entirely locally—instant tab switching, full `[Q]`/`[E]` and Arrow keyboard navigation, and zero vanilla UI flicker."*

### Scene 5 — Neon Retro-Modern Car Stereo Radio Deck (`1:02 – 1:18`)
- **Visual:** Open the custom Radio Deck (`mod.viui.radio open`). Highlight the cyan/magenta glowing chassis, smooth FM tuning needle (`87.5 – 108.0 MHz`), 20-bar animated equalizer, preset favorites `1–6`, vector pin toggles, circular station monogram badges (with real logo slot support via `d.radio_logo`), and volume/scrubber controls.
- **Caption / VO:** *"Design completely custom radio interfaces in Luau—animated FM dials, color-graded equalizers, presets, station search, and full keyboard or mouse control."*

### Scene 6 — Live Theme Hot-Swap & Stock `Game` Menu (`1:18 – 1:32`)
- **Visual:** Press `R` / switch from `viui-showcase` to `vice-midnight` live without restarting, open Stock Pause, and click **`Game`** to show the built-in local Stock `Game` menu (Save / Load / New Game cards, zero vanilla bounce).
- **Caption / VO:** *"Swap between focused packs or the all-in-one showcase live with zero restarts—and even Stock VIUI includes its own instant Game menu."*

### Scene 7 — Outro & Pack Authoring (`1:32 – 1:38`)
- **Visual:** Return to live gameplay HUD with clean fade.
- **On-Screen Text:** `VIUI v0.2.0  ·  Write Your Own Theme in Luau  ·  docs/LUAU_PACK_GUIDE.md`
- **Caption / VO:** *"Build and share your own UI packs in pure Luau—check the getting started guide and API reference to create yours today."*
