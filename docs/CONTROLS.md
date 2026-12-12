# Controls

[Back to README](../README.md)

A connected controller works, as does the keyboard and mouse while the window has focus.

### Native PC layout (default, `VICTORY_NATIVE_INPUT=1`)

By default, Victory maps keyboard keys, mouse buttons, and scroll wheel directly to the title's active in-game actions using [`config/native-keys.default.txt`](../config/native-keys.default.txt), while raw mouse input drives:

- **Direct 1:1 mouse camera (`VICTORY_MOUSE_CAMERA=direct`, default):** injects raw mouse counts directly into the title's look camera (`look_pull`, no stick deadzone, smoothing, or acceleration). Set `VICTORY_MOUSE_CAMERA=stick` (or `0`) to use emulated right-stick camera look instead.
- **Native World Map mouse (`VICTORY_MAP_MOUSE=full`, default):** releases the cursor automatically on the world map for 1:1 raycast cursor targeting, LMB click (`A`), LMB drag pan (`VICTORY_MAP_DRAG_SENS=2.5`, `VICTORY_MAP_DRAG_INVERT=1`), cursor-pivot scroll zoom & interior exit (`VICTORY_MAP_WHEEL_INVERT=1`), RMB (`B`), MMB (`X`), and X1/X2 (`LB`/`RB`). Set `VICTORY_MAP_MOUSE=wheel` for scroll-only zoom, or `0` to disable.
- **Vehicle camera auto-center (`VICTORY_VEHICLE_AUTO_CENTER=auto`, default):** holds the camera for 1.5 s after mouse movement before letting the title re-center behind the vehicle. Press **`F8`** in-game to cycle `auto` → `off` (never auto-centers) → `on` (stock title behavior).
- **Radial wheels & minigames:** holding `Tab` (weapon wheel) or `Q` in vehicles (radio wheel) pauses the camera and steers the radial wheel directly with the mouse (`R` = console `X`, `F` = console `Y`, scroll wheel = slot/zoom). Hold **`Left Alt`** on foot to steer the 360° right stick directly with the mouse for swipe/drag/turn minigames.
- **Aircraft (planes & helicopters):** `W`/`S` throttle, `A`/`D` rudder yaw, `I`/`J`/`K`/`L` or `Numpad 8`/`5`/`4`/`6` pitch and roll (car steering ramp is bypassed while flying).

#### Switches

- `VICTORY_NATIVE_KEYS=<path>`: custom key-binding file in the same format (hot-reloaded within 1 s while playing).
- `VICTORY_MOUSE_CAMERA=direct|stick`: `direct` (default) for 1:1 camera hook; `stick` (or `0`) for emulated right stick.
- `VICTORY_MOUSE_SENS=<float>`: scales mouse look sensitivity (default `1.0`).
- `VICTORY_ADS_SENS=<float>`: scales look sensitivity while aiming a weapon on foot (`0.1`–`2.0`, default `1.0`).
- `VICTORY_MOUSE_CAMERA_SENS=<float>`: base radians per mouse count for direct 1:1 camera (default `0.0015`).
- `VICTORY_MOUSE_INVERT_Y=1`: inverts vertical mouse look.
- `VICTORY_MAP_MOUSE=full|wheel|0`: world map mouse mode (default `full`).
- `VICTORY_MAP_DRAG_SENS=<float>`: map drag speed multiplier (default `2.5`).
- `VICTORY_MAP_DRAG_INVERT=1`, `VICTORY_MAP_WHEEL_INVERT=1`: invert map drag pan or scroll zoom.
- `VICTORY_VEHICLE_AUTO_CENTER=auto|off|on`: vehicle camera auto-center mode (default `auto`; `F8` cycles live).
- `VICTORY_LMB_MELEE=1`: on foot while unarmed, LMB also presses `X` (melee punch). Off by default.
- `VICTORY_PROMPTS=auto|xbox|keyboard|playstation`: redraws on-screen button prompts (`auto` default: PlayStation when a DualSense/DualShock 4 is connected or `VICTORY_DUALSENSE=1`/`VICTORY_DUALSHOCK=1` is set, Xbox when an XInput or generic HID controller is connected, or PC keycaps when using keyboard & mouse; `xbox` keeps stock icons; `keyboard` / `kbm` forces PC keycaps; `playstation` / `ps5` forces PlayStation symbols).
- `F2`, backtick/tilde (`` ` ``), or `F6`: toggles mouse capture (`F1` menu and the world map release and re-acquire automatically).
- `VICTORY_NATIVE_INPUT=0`: disables native KB/M mode (`VICTORY_KEYBOARD_EVENTS=0|1|log` overrides keyboard event forwarding independently).
- `VICTORY_DEBUG_PAD=1`: diagnostic log of stand-in pad state changes.

### Fallback keyboard layout (`VICTORY_NATIVE_INPUT=0`)

| Keys | Controller |
|---|---|
| W/A/S/D, I/J/K/L | Left stick, right stick |
| Arrows | D-pad |
| Enter, Backspace, X, Y | A, B, X, Y |
| Q/E, Z/C | Shoulders, triggers |
| F/H | Stick clicks |
| Esc, Tab | Menu, View |

### Static PC controller layout (`VICTORY_NATIVE_INPUT=0 VICTORY_KBM_PC=1`)

Setting `VICTORY_KBM_PC=1` on its own keeps Native PC mode active (so enabling the toggle in `run.conf` never breaks `W` car acceleration or weapon wheel bindings). To use the static controller-style PC layout instead, set **`VICTORY_NATIVE_INPUT=0`** together with **`VICTORY_KBM_PC=1`** (or `VICTORY_PC_CONTROLS=1`). It shares the same raw `WM_INPUT` capture, direct 1:1 camera, world-map mouse, and automatic vehicle driving detection (`F5` overrides on-foot/driving manually).

| Input | Controller |
|---|---|
| W/A/S/D | Left stick (`W`/`S` = RT/LT while driving) |
| I/J/K/L | Right stick fallback |
| Mouse | Direct 1:1 camera (or right stick with `VICTORY_MOUSE_CAMERA=stick`) |
| `F2`, backtick/tilde or `F6` | Toggles mouse capture |
| `F5` | Manual On-Foot / Driving override |
| Left / right mouse | RT / LT (on foot) or LB / RB (driving) |
| Left Shift / Right Shift, Enter | A |
| Space, X | X (Space = RB handbrake while driving) |
| R, Backspace | B |
| F | Y |
| Tab | LB |
| Q | RB |
| Left Ctrl / Right Ctrl | L3 |
| C, Caps Lock, H, middle mouse | R3 |
| E, Right arrow | D-pad Right (`E` = L3 horn while driving) |
| Up arrow, M | D-pad Up |
| Down arrow, Z | D-pad Down |
| Left arrow, G | D-pad Left |
| Esc | Menu (releases mouse capture in static mode) |
| P | Pause/Map |
| V | View |

`VICTORY_MOUSE_SENS` and `VICTORY_ADS_SENS` scale mouse look; `VICTORY_MOUSE_INVERT_Y=1` inverts Y.

### DualSense (`VICTORY_DUALSENSE=1`)

- Light bar, adaptive triggers and actuator haptics, as sent by the PS5 build.
- Two PS5-only behaviours are ported: the R2 throttle notch in vehicles, and
  how a single rumble strength is split between the two motors.
- Rumble adds to the haptics.
- Light bar and trigger output goes through `/dev/hidrawN`, which **must be
  writable by you** (Steam's udev rules do this).
- Haptics use channels 3 and 4 of the controller's USB audio device.
- **Haptics need wired USB.** Light bar and triggers over Bluetooth are untested.

### DualShock 4 (`VICTORY_DUALSHOCK=1`)

Light bar colours only, over USB or Bluetooth. No adaptive triggers or actuator
haptics.

`VICTORY_RUMBLE_GAIN` and `VICTORY_DUALSENSE_RUMBLE=0` apply to both Sony
controllers.
