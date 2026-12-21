# Show “Press X to jump”

[SDK 1.0](README.md) · [Controls API](api.md#controls) · [Playable example](../../examples/moonhop/README.md)

Which X? Bind Jump to the button the game actually reads. If you mean Xbox X,
that’s the **left** face button on a standard Web gamepad, index **2**.
PlayStation Cross is the **bottom** button, index **0**. Switching artwork
never changes what the player has to press.

These are actual SDK images for two possible Jump bindings. Read across a
row to see what changes when a player switches controllers.

| Jump binding | Xbox | PlayStation | Nintendo |
| --- | --- | --- | --- |
| Left · index 2 | ![X](images/xbox2.png) | ![Square](images/ps2.png) | ![Y](images/switch2.png) |
| Bottom · index 0 | ![A](images/xbox0.png) | ![Cross](images/ps0.png) | ![B](images/switch0.png) |

Nintendo X is on top, index 3. See [all four positions and layout overrides](../game-controls.md#face-button-prompts).
Infuser supplies labels and images. Your game decides when and where to draw them.

## Put a prompt in the HUD

In a hosted Web game, put `<p id="tutorial">Jump</p>` in the HUD. Use the
following in your game's module. Use your existing SDK import if you have one.
Pass the **actual pad** that just drove the action so Infuser can apply the
player's layout choice.

```js
import {input} from '/_infuser/sdk/v1.js';

const tutorial = document.querySelector('#tutorial');
const jump = {key: 'X', index: 2}; // Also read this in your gameplay code.
let activePad;
const unbind = input.bind('jump', ({device}) => {
  if (device === 'keyboard') return {label: jump.key};
  if (device === 'gamepad' && activePad?.mapping === 'standard') {
    return {pad: activePad, index: jump.index, label: 'Button ' + (jump.index + 1)};
  }
});

function showJump(device, pad) {
  activePad = pad;
  const prompt = input.prompt('jump', {device});
  if (!prompt) {
    tutorial.textContent = 'Jump';
    return;
  }
  tutorial.replaceChildren('Press ', prompt.text, ' to jump');
  if (!prompt.glyph) return;
  const icon = new Image();
  icon.alt = prompt.accessibleLabel;
  icon.onerror = () => icon.replaceWith(prompt.text);
  icon.src = prompt.glyph;
  tutorial.replaceChildren('Press ', icon, ' to jump');
}

showJump('keyboard');
```

Size the image with the text in your stylesheet. The `alt` text lets a
screen reader say “Press Square button to jump” for □.

```css
#tutorial img { width: 1.65em; height: 1.65em; vertical-align: middle; }
```

- In the [input loop](../../examples/moonhop/web/controls.js#L36-L54),
  call `showJump('gamepad', pad)` when a fresh press selects that pad.
  Use `tracker.sample(pad)` once per frame and share the returned indices
  with gameplay. A connected pad by itself should leave the prompt alone.
- Call `showJump('keyboard')` on keyboard use. For touch, give the player
  a tappable Jump button. On disconnect, clear held input and drop the
  old pad. [Moonhop's buttons](../../examples/moonhop/web/controls.js#L56-L72)
  work with or without an image.
- On a rebind, change the same `jump.index` used by gameplay and call
  `showJump` again with the current device and pad. For two players,
  keep each pad by seat and pass `{device, seat}` to `prompt`. The resolver
  receives both values. Call `unbind()` and dispose of your tracker when
  tearing down the input system.

## Image formats and transparency

| Property | `prompt.glyph` | `await input.rasterize(prompt, size)` |
| --- | --- | --- |
| Return value | URL-encoded `data:image/svg+xml,…` string | Base64 `data:image/png;base64,…` string |
| Size | Vector with 64 × 64 intrinsic dimensions and a 64 × 64 viewBox. Scales to any square. | Square in pixels. Default 64 × 64. Integer side length from 16 through 512. |
| Alpha | Transparent outside the shape, opaque dark face with white rim and lettering. | Same transparent corners and opaque face. Keep alpha when importing as a texture. |
| Use | Set `img.src` directly or decode for Canvas. | Use for a bitmap texture or a UI that only decodes PNG. |

Both images are generated locally. There is no asset pack to download.
For a 48-pixel HUD icon at 2× density, request a 96 × 96 texture. Decode
once per change of glyph or size. Keep the accessible label in the UI.

```js
async function jumpTexture() {
  const prompt = input.prompt('jump', {device: 'gamepad'});
  if (!prompt?.glyph) return null;
  try {
    const png = await input.rasterize(prompt, 96);
    if (!png) return null;
    const image = new Image();
    image.src = png;
    await image.decode();
    return image; // e.g. ctx.drawImage(image, x, y, 48, 48)
  } catch {
    return null; // Keep the text prompt if decoding failed.
  }
}
```

## When there is no image

| Situation | Result and what to show |
| --- | --- |
| No binding for this action, seat or device, or no usable label | `prompt()` returns `null`. Hide the shortcut or show the action by itself. |
| Standard pad, index 0–3 | The SDK chooses the face label, circular image and spoken name. A player's Library override takes priority over automatic detection. |
| Other button or non-standard mapping | Supply a tested `label` and optionally `accessibleLabel` in the resolver. You get text and `glyph: null`. Never infer a face position for an unmapped controller. |
| Keyboard or mouse | A label of 1–5 ASCII letters, digits or × ○ □ △ gets a rounded keycap. Other labels such as `Shift+X` still work as text. |
| Missing glyph or invalid raster size | `rasterize()` returns `null`. Use `prompt.text` when present. |

## Godot Web

The [Godot helper](../../examples/godot-web/addons/infuser/infuser.gd#L196-L218)
returns **text** from Input Map. Bind `jump` in Project Settings. Pass the
active Godot joypad device ID, or use the default for keyboard and mouse.
Refresh this label after SDK startup, on device changes and after rebinding.

```gdscript
func update_jump_hint(joypad: int = -1) -> void:
    var label := Infuser.action_label(&"jump", joypad)
    $JumpHint.text = "Press %s to jump" % label if label != "" else "Jump"
```

Godot Web passes the browser's current `Gamepad.index` as the joypad ID.
Use the device ID from the input event, even when the connected IDs have gaps.
The helper looks up that pad's Library layout for standard face buttons.
Two pads can both be called “Standard Gamepad Mapping” and still show different
labels. Never save the slot as a player identity. If the SDK has no label, the
helper uses the same fallback as native games, using the engine's controller
name, a position such as West or the engine's event text.
Use a font with the face symbols or supply your own textures. Copy the updated
`bridge.js` and `infuser.gd` together before exporting an existing project.
