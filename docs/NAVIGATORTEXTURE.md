# Navigator Texture

A bus model can declare an in-cockpit GPS display. The game draws the navigator's map on the
display, including the route, next turn, next stop, speed, and speed limit.

This is an openOMSI extension. OMSI 2 does not have the navigator and leaves the declared
texture slot empty.

## Model configuration

```ini
[navigatortexture]
800
480
elec_busbar_av

[mesh]
gps_screen.o3d

[matl]
gps_screen.dds
0

[useNavigatorTexture]
0
```

- `[navigatortexture]` declares width and height in pixels (each limited to 1-4096), followed
  optionally by a script variable that powers the display. A value of `0` makes it black;
  other values turn it on. If the variable is omitted or is not available in the vehicle's
  scripts, the display stays on.
- `[useNavigatorTexture] n` binds the material to the `n`-th navigator texture declared in the
  model, starting at `0`. The material's texture name identifies the slot; the navigator
  supplies its image.
- Navigator textures share their script-texture index space with `[scripttexture]` and
  `[htmltexture]` declarations. `[useScriptTexture]` can also bind the corresponding shared
  slot.

Model the display as a mesh or material UV-mapped to the whole texture. The layout adapts to the
screen's aspect ratio; wide, short screens use smaller text. An 800x480 texture is generally
sufficient and costs less to render than a larger one.

Only the local player's bus is given a live navigator screen; AI and other players' screens
remain black. The bus display is independent of the navigator panel setting, and keeps its last
image while the full-screen city map is open. Only the first `[navigatortexture]` declaration
is used.
