# Record a local prologue take

Connect the primary controller before starting. Close other game sessions.
Use the local `Record-Prologue.cmd` to capture a take on Series X. The launcher
continues to replay the existing reference.

1. Let the shaders and pipelines finish loading. The recorder sends one start
   press. Leave the sticks and triggers neutral until the game gives you control.
2. Play the full prologue, including the boat. Keep movements simple. Leave the
   controller connected until the game closes.
3. At the end, release the controls and press **F8** with the game in front.
   Wait for the console to confirm that it verified both copies. Closing the
   game window directly can lose the take.

Each attempt has its own UTC folder under `takes`. A successful capture creates
`recording`, `backup` and `recording.sha256.json`. Check the route before using
it as a reference. Verification checks the controller stream and frame timestamps.
It cannot establish that the player followed the intended route.

## Local setup

Use Python 3.9 or later. Run the setup check without starting the game.

```powershell
python -I -B -u tools/frame-report/record_prologue.py --root "<installation>" --bank "<private recording folder>" --check
```

The private folder holds the original `reference`, `backup` and
`reference.sha256.json`. Its local `recording-setup.json` pins the original
`session` folder name under `sessions`, the `build` SHA-256 for the installed
executable and the `profile` file hashes returned by `profile_files`.
Keep these files local. Never include player data in an update or a public release.

Each start takes a new copy of the player's configured `Player/v4` and
`SettingsProfileSettings/v1` containers and the benchmark preset.
No mission save is imported. The game writes `Player/v5` during startup.
The recorder measures the first committed `SARC0015/v1` from the start of
simulation and stores the elapsed microseconds in `route.json` as
`first_mission_us`. The next mission save can remove that first version.

Both profile types synchronize on the first mission save. When integrating a
new take, update `FIRST_MISSION_US` from its `route.json` and review the other
checkpoints, input boundaries and hashes. The recorder preserves the original
reference separately. The automatic replay and score include the boat
through the last input recorded before F8. Check the first boat acceleration
and final timestamp whenever the source recording changes.
