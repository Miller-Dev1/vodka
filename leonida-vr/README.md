# Leonida VR on VODKA (test builds)

This fork adds the [Leonida VR](https://github.com/Daniel-191/Leonida-VR) headset patch to [VODKA](https://github.com/skuza-oss/vodka). You see the game on a large floating screen in your headset, with each eye getting its own picture built from the game's depth. Turning your head turns the game camera. All the changes are in one commit on the `leonida-vr` branch, and the commit message lists them.

**Status: experimental and untested on this fork.** The VR code was tested on the LarpCity runner with an Oculus Rift S. This VODKA port is new, and its first test runs are on a SteamVR headset (Shiftall MeganeX superlight 8K).

## Testers: install

1. Have a working VODKA install that already runs the game.
2. Download `Leonida-VR-Setup.bat` from the [latest release](https://github.com/Miller-Dev1/vodka/releases/latest) and run it. You can put it in your VODKA folder first, or it asks where that folder is.
3. It makes a separate `...-VR` copy of your VODKA folder and puts the VR build in it. Your original folder isn't touched.
4. Start the game with `Start-Leonida-VR.bat` in the VR copy. The script prints the remaining steps: set the OpenXR runtime, and turn frame generation, Frame Warp and HDR off.

Each release zip holds this fork's `vodka.exe`, its replacement shaders and Khronos's OpenXR loader. It contains no game files. GitHub Actions builds it from the commit named in the release (see [the workflow](../.github/workflows/leonida-vr-release.yml)).

## Settings while playing

Edit `vr.txt` in the VR copy. The game reloads it about twice a second.

| Setting | What it does |
| --- | --- |
| `recenter` | Change the number to recentre on where you're facing |
| `distance`, `width`, `height` | Where the screen sits, in metres |
| `stereo`, `ipd`, `depth`, `closest` | Strength and comfort of the 3D effect |
| `contrast`, `saturation`, `gamma` | Colour. The defaults were tuned on a Rift S LCD; on an OLED headset start from 1, 1, 1 |
| `vr = off` | Closes the headset session; the game keeps running |

## Reporting a test

Note the headset, GPU, the release tag, what you saw and your `vr.txt`. Attach the game log (`vodka.exe config` shows the data folder). Lines starting with `VR EXPERIMENT` are this patch's.

## Licence

GPL-3.0-or-later, as VODKA and LarpCity. The bundled `openxr_loader.dll` is Khronos's, under Apache-2.0.
