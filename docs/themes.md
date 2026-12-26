# Library design and themes

Use one interaction model across themes. [Shared markup](../web/index.html)
and [Library code](../web/clubhouse.js) own behavior, permissions and accessibility.
[Shared CSS](../web/clubhouse.css) owns responsive defaults and interaction
states. Keep the [desktop companion](../desktop/README.md) separate.

## Design decisions

- Lead with the task and the game artwork. Cut slogans, repeated headings
  and explanations that only repeat a control's label. Use **Library** in
  player-facing copy. Keep admin actions in their menus.
- Keep **Play** prominent. Put secondary launch options beside it. Let the
  game choose modes. Only offer Join for an advertised target. Preserve
  keyboard, touch and controller access without depending on hover.
- A title can wrap upward without pushing Play below the card. Keep author
  and active-player actions reachable. Confine tags to one row and expose
  overflow without hiding text. Reserve a quiet surface for loading artwork.
  Use the [cover guide](card-art-guide.md) and [crop preview](design-explorations/card-art-guide/README.md)
  to check composition against the real Library.
- Keep reactions constructive and optional. Never require a review after
  play. Protect drafts, focus, scroll position and open menus across refresh.
  A retained control should keep its identity when the data is unchanged.
- Use responsive feedback sparingly. Honor reduced motion and forced colors.
  Chat pointers follow [speakers in view](library-chat.md#conversations).
  If a theme moves the portraits, set `--chat-stack` and `--chat-anchor`
  for the new geometry. Keep visual, reading and keyboard order coherent.
- Reserve the player toolbar outside the game's viewport. Games own their
  [control prompts](game-controls.md). Library controls must not steal play input.

## Add or change a theme

1. Register a stable ID with `preview` status in the
   [catalog](../web/themes.js). Use that file for the current default,
   selectable themes and schemes. Keep the same feature set in every theme.
2. Start from [Nightglass tokens](../web/themes/nightglass.css). Scope
   overrides to `[data-theme="your-id"]`. Use unique font names because
   `@font-face` is global. Package textures, fonts and licenses together.
   Check hardcoded shared surfaces alongside tokens such as
   `--feedback-bubble`, `--detail-panel` and `--browser-chrome`.
3. Register the top-level stylesheet and assets in
   [the server allowlist](../src/portal/themes.rs) (`FILES` and `bytes`).
   Update appearance validation if adding schemes. The server fingerprints
   these files. Keep assets local and preserve the production CSP.
4. Keep the baseline and shared stylesheets linked. Let the bootstrap load
   the active sheet before switching `data-theme`. Linking every candidate
   in HTML increases startup cost and can change font rendering for everyone.
5. Preserve [per-profile appearance](profiles.md#per-group-vs-per-device-settings)
   across devices, visits and upgrades. The chooser can use the last browser
   theme. A seasonal override must restore the saved choice without writing
   the temporary theme to the profile.
6. Promote a reviewed theme to `stable` independently of making it the
   default. Before retiring a theme, provide a stable fallback for stored IDs
   and test old preferences with the new server.

## Review a change

Use the [browser setup](development.md#browser-journeys). Compare the same
content at desktop, tablet and 320px/390px phone widths. Check sign-in,
profile switching, filters, search, long titles, loaded and missing art,
guest and multiplayer launches, reactions, chat, Recently and admin dialogs.
Test keyboard focus, touch, reduced motion and high contrast. Check the same
open dialog before and after switching themes.

```sh
node --test tests/themes.mjs
INFUSER_TOUCH=1 node tests/library_detail_journey.mjs
node tests/library_art_journey.mjs
node tests/profile_appearance_journey.mjs
node tests/chat_emoji_journey.mjs
node tests/thanksgiving_journey.mjs  # Thanksgiving, Infusemas and Newfuser
```

Compare computed styles and bounding boxes for unintended layout changes.
Chrome can repaint text differently when a font face loads, even at identical
geometry. Screenshots alone cannot verify behavior. Keep temporary captures in
`.local/`. Pin ordinary browser journeys to a non-holiday date for theme
selection while leaving app timers running.
