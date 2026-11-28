Approved by ac's request in https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/325 (option 1).

## 1. Measure

- [x] 1.1 throwaway session: capture Claude Code's scrolled screens, page and wheel step sizes, the pinned row and the pill

## 2. Manifest

- [ ] 2.1 `[answer_anchor]` parse, validate, compile, reload; Claude manifest entry; check script keys
- [ ] 2.2 engine tests with synthetic anchors and screens

## 3. Server

- [ ] 3.1 `pane.scroll_to_last_answer` schema, docs, method shape freeze, view policy
- [ ] 3.2 pending operation in the headless loop, guards and aborts
- [ ] 3.3 state machine tests with a fake app

## 4. Client

- [ ] 4.1 `scroll_to_last_answer` key, config template and reference, help entry
- [ ] 4.2 scroll mode queue sends the method; tests

## 5. Verify

- [ ] 5.1 live: long answer, tool-call answer, started from an older turn
- [ ] 5.2 live: the key in a debug TUI client
- [ ] 5.3 `just check`
