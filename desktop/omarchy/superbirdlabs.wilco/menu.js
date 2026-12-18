.pragma library
// What the wing's menu reads: the Omarchy config lines the app writes (crates/wilco/src/desktop.rs)
// and the app's own note beside wilco.line ($XDG_RUNTIME_DIR/wilco.menu).

// Wilco starts with the computer: a launch_on_start of wilco itself ("wilco" or a path ending in
// /wilco), not commented out; the same rule as is_our_start in desktop.rs.
function startsWithComputer(text) {
  return String(text || "").split("\n").some(function (l) {
    return /^o\.launch_on_start\((.*\/wilco"|"wilco")\)$/.test(l.trim())
  })
}

// Wilco's shortcut `which` (ask, talk) as keys read out: "SUPER + A" is "Super A"; "" when none.
function shortcut(text, which) {
  var tag = "-- wilco:" + which
  var line = String(text || "").split("\n").filter(function (l) {
    var t = l.replace(/\s+$/, "")
    return t.slice(-tag.length) === tag
  })[0]
  var keys = line ? (line.split('"')[1] || "") : ""
  if (!/^[A-Z0-9 +]{1,40}$/.test(keys)) return ""
  return keys.split(" + ").map(function (w) { return w.length > 1 ? w[0] + w.slice(1).toLowerCase() : w }).join(" ")
}

// The face file and what Unload all frees; anything odd reads as nothing.
function note(text) {
  try {
    var m = JSON.parse(text)
    return {
      face: typeof m.face === "string" && /^\/[^\n]{1,300}\.webp$/.test(m.face) ? m.face : "",
      frees: typeof m.frees === "string" ? m.frees.slice(0, 16) : "",
    }
  } catch (e) {
    return { face: "", frees: "" }
  }
}

// Whether the app's private desk is up, as the app writes it ($XDG_RUNTIME_DIR/wilco.desk);
// anything odd reads as no desk.
function desk(text) {
  return String(text || "").trim() === "up"
}

// The call going on, as the app writes it ($XDG_RUNTIME_DIR/wilco.call): who is on the line, and
// whether it is muted; anything odd reads as no one.
function call(text) {
  try {
    var c = JSON.parse(text)
    return { who: typeof c.who === "string" ? c.who.slice(0, 40) : "", muted: c.muted === true }
  } catch (e) {
    return { who: "", muted: false }
  }
}
