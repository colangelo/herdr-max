-- herdr-keys.lua: herdr's chords inside adapter windows (openspec/changes/rex-viewer-over-herdr-core, D8).
--
-- NOT INSTALLED by the change that adds it. the machine owner installs it through their dotfiles in phase 2.8:
--   ~/.config/rex/herdr-keys.lua, and in ~/.config/rex/init.lua:  require("herdr-keys")
-- Set the options first when they differ from the defaults:
--   HERDR_KEYS = { prefix = "ctrl+s", herdr = "/opt/homebrew/bin/herdr-max", herdr_args = { "--session", "default" } }
--
-- First cut (phase 1): the rows marked `lua` in KEYS.md. Written from the Rex Lua reference
-- (rex.bind, rex.action, rex.mode, rex.invoke, rex.client.queue, rex.exec, rex.session.view);
-- `rex config check` loads it, but no Rex GUI client has run it yet (G9's hands-on half).
--
-- What it does, and what it leaves alone:
--   * every binding acts only when the focused block carries an `hm:<pane_key>` label (an adapter
--     block); in any other Rex block the chord is not handled and reaches the program;
--   * a herdr action runs the herdr CLI against the pane named by the block label, and, where the
--     result must show in Rex at once (focus, zoom, tabs), also runs Rex's own action. herdr stays
--     the authority; the adapter (herdr_rex.py, tasks 2.5) makes Rex follow a herdr-side split, resize,
--     swap, zoom or move, and maps a split drag or zoom made in Rex back to herdr;
--   * ctrl+\ (hc's detach chord) is swallowed in adapter blocks, so `hc attach` is never detached.

local cfg = rawget(_G, "HERDR_KEYS") or {}
local PREFIX = cfg.prefix or "ctrl+b"
local HERDR = cfg.herdr or "herdr-max"
local HERDR_ARGS = cfg.herdr_args or {}
local OWN = "hm:"
-- an adapter block label is hm:<pane_key>, then optional suffixes after U+00B7 (wait:<cause>, passive)
local SEP = "\194\183"
local ADAPTER = cfg.adapter or { "herdr-rex" }       -- the command that runs herdr_rex.py
local ADAPTER_ARGS = cfg.adapter_args or {}           -- its flags: --herdr-session, --rex-server, ...

local function key_of(label)
  local rest = label:sub(#OWN + 1)
  local cut = rest:find(SEP, 1, true)
  return cut and rest:sub(1, cut - 1) or rest
end

local function log(msg)
  if rex.log then rex.log("herdr-keys: " .. tostring(msg)) end
end

-- the label of the block the key was pressed in, or nil
local function block_label(ctx)
  if not ctx or not ctx.block_id then return nil end
  local view, err = rex.session.view{ session_id = ctx.session_id }
  if not view then log("session.view: " .. tostring(err)) return nil end
  for _, w in ipairs(view.windows or {}) do
    for _, layer in ipairs(w.layers or {}) do
      for _, b in ipairs(layer.blocks or {}) do
        if b.block_id == ctx.block_id then return b.label end
      end
    end
  end
  return nil
end

local function is_hm(ctx)
  local l = block_label(ctx)
  return l ~= nil and l:sub(1, #OWN) == OWN
end

local function herdr(args)
  local argv = { HERDR }
  for _, a in ipairs(HERDR_ARGS) do argv[#argv + 1] = a end
  for _, a in ipairs(args) do argv[#argv + 1] = a end
  local r, err = rex.exec(argv, { timeout = 5 })
  if not r then log("cannot run " .. HERDR .. ": " .. tostring(err)) return nil end
  if not r.ok then log(table.concat(args, " ") .. ": " .. (r.stderr or "")) return nil end
  return r.stdout
end

local function snapshot()
  local out = herdr({ "api", "snapshot" })
  if not out then return nil end
  local d = rex.json.decode(out)
  if not d then return nil end
  return (d.result and d.result.snapshot) or d.snapshot or d
end

-- the herdr pane id of the focused adapter block
local function pane_of(ctx)
  local label = block_label(ctx)
  if not label or label:sub(1, #OWN) ~= OWN then return nil end
  local key = key_of(label)
  local snap = snapshot()
  if not snap then return nil end
  for _, p in ipairs(snap.panes or {}) do
    if p.pane_key == key then return p.pane_id, snap, p end
  end
  return nil
end

local function native(name, args)
  local ok, err = pcall(rex.client.queue, name, args)
  if not ok then log("rex action " .. name .. ": " .. tostring(err)) end
end

-- ---------------------------------------------------------------- actions

local function pane_action(name, title, fn)
  rex.action{
    name = name,
    title = "herdr: " .. title,
    category = "herdr",
    args = { dir = "string?", n = "integer?" },
    run = function(ctx, args)
      local pane, snap, rec = pane_of(ctx)
      if not pane then return nil end
      return fn(pane, snap, rec, args or {})
    end,
  }
end

rex.action{
  name = "hm_enter_prefix",
  title = "herdr: prefix",
  category = "herdr",
  run = function() native("client.mode.enter", { name = "hm", once = true }) end,
}

rex.action{
  name = "hm_enter_nav",
  title = "herdr: resize mode",
  category = "herdr",
  run = function() native("client.mode.enter", { name = "hm-nav" }) end,
}

pane_action("hm_focus", "focus pane", function(pane, _, _, a)
  native("pane.focus." .. a.dir)
  herdr({ "pane", "focus", "--pane", pane, "--direction", a.dir })
end)

pane_action("hm_swap", "swap pane", function(pane, _, _, a)
  herdr({ "pane", "swap", "--pane", pane, "--direction", a.dir })
  native("pane.move." .. a.dir)
end)

pane_action("hm_split", "split pane", function(pane, _, _, a)
  -- the adapter adds the Rex block when herdr reports the new pane
  herdr({ "pane", "split", pane, "--direction", a.dir })
end)

pane_action("hm_close", "close pane", function(pane)
  herdr({ "pane", "close", pane })
end)

pane_action("hm_respawn", "respawn pane", function(pane) herdr({ "pane", "respawn", pane }) end)
pane_action("hm_zoom", "zoom pane", function(pane)
  native("pane.zoom")
  herdr({ "pane", "zoom", pane })
end)
pane_action("hm_balance", "balance panes", function(pane)
  native("pane.balance")
  herdr({ "pane", "balance", "--pane", pane })
end)
pane_action("hm_resize", "resize pane", function(pane, _, _, a)
  native("pane.resize", { direction = a.dir })
  herdr({ "pane", "resize", "--pane", pane, "--direction", a.dir })
end)
pane_action("hm_clear", "clear pane", function(pane) herdr({ "pane", "clear", pane }) end)
pane_action("hm_sync", "sync panes", function(pane) herdr({ "pane", "sync", pane }) end)
pane_action("hm_break", "break pane to new tab", function(pane)
  herdr({ "pane", "move", "--new-tab", pane })
end)
pane_action("hm_cycle", "cycle pane", function(_, _, _, a)
  native(a.dir == "next" and "pane.focus_next" or "pane.focus_previous")
end)

-- tabs: a herdr tab is one Rex window, so Rex's own tab actions show the result at once
local function tab_ids(snap, rec)
  local ids = {}
  for _, t in ipairs(snap.tabs or {}) do
    if t.workspace_id == rec.workspace_id then ids[#ids + 1] = t.tab_id end
  end
  return ids
end

pane_action("hm_tab_step", "next / previous tab", function(_, snap, rec, a)
  native(a.dir == "next" and "client.tab.next" or "client.tab.previous")
  local ids, idx = tab_ids(snap, rec), nil
  for i, id in ipairs(ids) do if id == rec.tab_id then idx = i end end
  if idx and #ids > 0 then
    local to = ids[((idx - 1 + (a.dir == "next" and 1 or -1)) % #ids) + 1]
    herdr({ "tab", "focus", to })
  end
end)

pane_action("hm_tab_goto", "go to tab", function(_, snap, rec, a)
  native("client.tab.goto", { index = a.n })
  local id = tab_ids(snap, rec)[a.n]
  if id then herdr({ "tab", "focus", id }) end
end)

pane_action("hm_tab_new", "new tab", function(_, _, rec)
  herdr({ "tab", "create", "--workspace", rec.workspace_id })
end)
pane_action("hm_tab_close", "close tab", function(_, _, rec) herdr({ "tab", "close", rec.tab_id }) end)
pane_action("hm_ws_new", "new workspace", function() herdr({ "workspace", "create" }) end)
pane_action("hm_ws_close", "close workspace", function(_, _, rec)
  herdr({ "workspace", "close", rec.workspace_id })
end)
pane_action("hm_mark_seen", "mark all read", function() herdr({ "pane", "mark-seen" }) end)

-- adapter extra (D10): Rex's own port discovery sees only `hc attach`, so the adapter asks herdr-core
-- (`hc get`) for the listening ports of the pane's program and opens a Rex forward to the only one.
-- Several ports: it lists them and opens none (run `herdr-rex forward --pane <id> --open --port N`).
pane_action("hm_forward", "forward the pane's listening port", function(pane)
  local argv = {}
  for _, a in ipairs(ADAPTER) do argv[#argv + 1] = a end
  argv[#argv + 1] = "forward"
  for _, a in ipairs(ADAPTER_ARGS) do argv[#argv + 1] = a end
  for _, a in ipairs({ "--pane", pane, "--open", "--detach" }) do argv[#argv + 1] = a end
  local r, err = rex.exec(argv, { timeout = 20 })
  if not r then log("cannot run herdr-rex forward: " .. tostring(err)) return nil end
  log("forward: " .. (r.stdout or "") .. (r.stderr or ""))
end)

-- ---------------------------------------------------------------- bindings

-- the prefix: only adapter blocks enter the herdr mode; elsewhere the key reaches the program
rex.bind(PREFIX, function(ctx)
  if not is_hm(ctx) then return false end
  rex.invoke("hm_enter_prefix")
  return true
end)

-- hc's detach key would leave an empty block: swallow it in adapter blocks only
rex.bind("ctrl+\\", function(ctx) return is_hm(ctx) end)

rex.mode("hm", { exclusive = true })

local dirs = { h = "left", j = "down", k = "up", l = "right" }
for key, dir in pairs(dirs) do
  rex.bind("hm/" .. key, "hm_focus", { dir = dir })
  rex.bind("hm/shift+" .. key, "hm_swap", { dir = dir })
end
rex.bind("hm/v", "hm_split", { dir = "right" })
rex.bind("hm/-", "hm_split", { dir = "down" })
rex.bind("hm/x", "hm_close")
rex.bind("hm/ctrl+x", "hm_respawn")
rex.bind("hm/z", "hm_zoom")
rex.bind("hm/=", "hm_balance")
rex.bind("hm/shift+s", "hm_sync")
rex.bind("hm/shift+1", "hm_break")
rex.bind("hm/tab", "hm_cycle", { dir = "next" })
rex.bind("hm/shift+tab", "hm_cycle", { dir = "previous" })
rex.bind("hm/c", "hm_tab_new")
rex.bind("hm/n", "hm_tab_step", { dir = "next" })
rex.bind("hm/p", "hm_tab_step", { dir = "previous" })
rex.bind("hm/shift+x", "hm_tab_close")
rex.bind("hm/shift+n", "hm_ws_new")
rex.bind("hm/shift+d", "hm_ws_close")
rex.bind("hm/shift+m", "hm_mark_seen")
rex.bind("hm/f", "hm_forward")
for i = 1, 9 do rex.bind("hm/" .. i, "hm_tab_goto", { n = i }) end
rex.bind("hm/r", "hm_enter_nav")

-- resize mode: h/j/k/l repeat until Esc (Rex leaves a mode on Escape), #324
rex.mode("hm-nav", { exclusive = true })
for key, dir in pairs(dirs) do
  rex.bind("hm-nav/" .. key, "hm_resize", { dir = dir })
  rex.bind("hm-nav/shift+" .. key, "hm_swap", { dir = dir })
end
rex.bind("hm-nav/=", "hm_balance")
rex.bind("hm-nav/enter", "client.mode.exit")
