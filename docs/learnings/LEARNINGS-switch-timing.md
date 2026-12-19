# Switch timing: where a switch's time goes

`window.k2SwitchTiming` (`src/renderer/lib/switch-timing.ts`) traces every switch
between agents, and between Home and Agents, in this window.

## Turn it on

In the window's web inspector console:

```js
k2SwitchTiming.enable()      // remembered: localStorage['k2.debug.switchTiming'] = '1'
k2SwitchTiming.enable(false) // off
```

Then switch. One line per switch, printed when it settles (terminal live and
Thread drawn, or 3 s after the click):

```
[switch-timing] #12 workspace 7f3c…:a91e… handler=1 store=2 restore=3 terminal_frame=21(webgl-reused ready) terminal_live=21(webgl-reused) thread_paint=19(some 25) first_content=19 cli=[POST projects/activate 9ms, GET thread 14ms]
```

All numbers are ms after the click (the input event's own time stamp).

| Stage | Meaning |
|---|---|
| `handler` | click to the switch body running (input queue delay) |
| `store` | the projects store holds the new workspace |
| `restore` | `restoreWorkspace` resolved (its tabs are in the store) |
| `page_paint` | first frame after a Home <-> Agents page change |
| `terminal_frame` | first frame a terminal on screen painted; note = painter (`webgl-reused`, `webgl-new`, `dom`) and the pane's phase |
| `terminal_live` | a terminal on screen painted with its grid socket attached (`ready`) |
| `thread_paint` | first frame the Thread drew its messages (`some N`) or its empty start |
| `first_content` | the earliest of the paint stages: click to first visible new content |
| `cli=[…]` | the `/cli` calls that started during the switch (from `k2CliTiming`'s ring), total ms and queue wait (`qN`) |

Other helpers: `k2SwitchTiming.table()`, `.summary()` (medians over the last 50
switches), `.last()`, `.list()`, `.clear()`. Recording is always on and costs a
few number writes per switch; only the console line needs the setting.

## Targets (0.46.18)

With the daemon healthy: click to first visible new content under 100 ms, click
to an interactive terminal (`terminal_live`) under 200 ms, at the median.

## What makes a switch fast (and must stay true)

### Styles: nothing may make WebKit look at the whole window

Nearly all of a switch used to be WebKit working out the styles of every
element in the window again, kept chats included (300 to 450 ms for a chat that
was ready, and more with every chat kept). Five things did it. Each costs
100 ms or so with a few chats kept, and none shows in Chromium's profile as
more than a few ms, so measure in WebKit:

- A `<style>` drawn inside a component. It comes and goes with it. Use
  `components/ui/SharedStyle.tsx`: the rules are added once and stay.
- `:not(:has(...))` on anything but the end of a selector (the divider before
  the tab strip's +). Say it with an attribute instead.
- Tailwind's `space-y-*`, `space-x-*` and `divide-*`, which ask `:last-child`
  of every element; and `group-focus-within:*` / `group-hover:*`. Both are put
  another way as the CSS is built (`lib/webkit-css-vite-plugin.ts`, which fails
  the build if one is left).
- Changing `pointer-events` on a chat, which its whole subtree inherits: about
  20 ms each. (`visibility` is inherited too and costs a kept chat nothing that
  can be measured.)
- Taking a chat out of one element and putting it in another: 40 to 60 ms out
  and the same in.

### The rest

- The pinned Chats of the last agents are kept (`PinnedChatRetainer`). On the
  Agents page they lie on top of each other on one layer, and a switch moves
  one out of sight and one in with a transform
  (`components/AgentPane/pinnedChatPlace.ts`). `K5_CHAT_STAGE_OFF = '1'` goes
  back to moving them between elements.
- Nothing may reach a chat that is out of sight: not a key, a paste, an Enter,
  dictation or the cursor (`lib/off-window-chat.ts`). It is
  `visibility: hidden` from the step that hides it, so Tab, VoiceOver and
  `focus()` pass it by at once; a gate at the document stops what still goes to
  the box it was begun in (dictation, words being composed). `inert` does the
  first half too, and made a switch between kept chats about 15 ms slower
  (M5, median 68-75 ms against 48-57). Inside a chat, write
  `visibility: inherit`, never `visible`: that shows through. This rule comes
  before any millisecond here.
- Ten chats are kept (five on a server elsewhere; more when more are pinned to
  the top), three sockets each. The one on screen dials first, and failures of
  the others never hold it up (`lib/grid-dial-queue.ts`). A dial belongs to
  whoever asked for it: they take it back as they go, and it stays when the
  same terminal is only shown or hidden.
- Known limit: a far server answers HTTP/1.1, six requests at a time. Twelve
  hops in under three seconds queue over 300 requests, and the one that starts
  the last agent's terminal (`ensure-pinned-chat`) waits behind them for some
  seconds.
- A hidden pane holds no WebGL context. Its surface becomes the one spare
  (`glSurfacePool.ts`, emptied, freed after 30 s) that the next pane to show
  takes, and the glyph atlas is one per font (`atlasCache.ts`). A show reusing
  them costs ~2 ms in headless WebKit against ~15-19 ms building a context,
  programs and atlas (`webglPainter.showCost.wktest.ts`).
- The tab on screen mounts first; the workspace's other tabs load after it has
  painted (`components/Terminal/backgroundTabs.ts`).
- The Thread paints its cached copy in the first frame (`threadViewCache.ts`).
- Nothing in the switch body awaits the network, and which agent to open next
  time is written once the hops settle (`lib/last-active-persist.ts`).

## Measure it

`tests/switch` runs the built app in WebKit on a stand-in daemon with a chosen
delay per trip:

```
K2_BRAND_DIR=$PWD/brand/k5 npx vite build --config tests/switch/vite.config.ts
npx playwright test --config tests/switch/playwright.config.ts            # all
bash tests/switch/compare.sh <base commit>                                # before and after, back to back
```

`measure` prints times. `counts` is the guard: layouts forced, chats moved,
daemon calls and sockets per switch, the same however many chats are kept.
`switching` is what must never go wrong (where a key goes, drafts, scroll,
sizes), and `wrong-agent` the same at random: 200 quick switches while typing,
pasting, dictating and opening dialogs. `scripts/ci/switch-guard.sh` runs those three on a
Mac, nightly and before a release. `profile` says where one switch's time goes. For the engine's own side,
`sample <WebContent pid>` while switching names the WebCore functions.
