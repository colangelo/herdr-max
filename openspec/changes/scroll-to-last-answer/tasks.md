Approved by ac's request in https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/325 (option 1).

## 1. Measure

- [x] 1.1 throwaway session: capture Claude Code's scrolled screens, page and wheel step sizes, the pinned row and the pill

## 2. Manifest

- [x] 2.1 `[answer_anchor]` parse, validate, compile, reload; Claude manifest entry; check script keys
- [x] 2.2 engine tests with synthetic anchors and screens

## 3. Server

- [x] 3.1 `pane.scroll_to_last_answer` schema, docs, method shape freeze, view policy
- [x] 3.2 pending operation in the headless loop, guards and aborts
- [x] 3.3 state machine tests with a fake app

## 4. Client

- [x] 4.1 `scroll_to_last_answer` key, config template and reference, help entry
- [x] 4.2 scroll mode queue sends the method; tests

## 5. Verify

- [x] 5.1 live: long answer, tool-call answer, started from an older turn
- [x] 5.2 live: the key in a debug TUI client
- [x] 5.3 `just check`
