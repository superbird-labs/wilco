import QtQuick
import QtQuick.Effects
import QtQuick.Shapes
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "wing.js" as W
import "menu.js" as M

// The wing from the app, drawn in the bar's own colour. It rests flat,
// lifts and tilts in the accent colour while the computer works, and is dimmed when
// the app is not running, and is red while a call is live. A click opens the panel (and starts
// the app, or shows the call); a right click opens the wing's menu: during a call Mute or Unmute
// and Hang up first, while the private desk is up Stop the private desk, then Ask, Open, Talk out
// loud, Unload all, Start with the computer, Settings, Quit. Each item runs a `wilco` command.
BarWidget {
  id: root
  moduleName: "superbirdlabs.wilco"
  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  // call, work, rest or off: written by the app to $XDG_RUNTIME_DIR/wilco.state
  property string appState: "off"
  // the private desk is up: $XDG_RUNTIME_DIR/wilco.desk
  property bool deskUp: false
  readonly property bool onCall: appState === "call"
  // who is on the call and whether it is muted: $XDG_RUNTIME_DIR/wilco.call
  property string callWho: ""
  property bool callMuted: false
  // what the machine is doing, in one line: written by the app to $XDG_RUNTIME_DIR/wilco.line
  property string appLine: ""
  readonly property bool working: appState === "work"
  readonly property real markHeight: Math.round((root.bar && root.bar.barSize ? root.bar.barSize : Style.bar.sizeHorizontal) * 0.66)
  readonly property real scaleBy: markHeight / W.H

  // the face of the model that answers, and what Unload all frees: $XDG_RUNTIME_DIR/wilco.menu
  property string menuFace: ""
  property string menuFrees: ""
  // read from the Omarchy config the app changes: hypr/autostart.lua, hypr/bindings.lua
  property bool startsWithComputer: false
  property string askKeys: ""
  property string talkKeys: ""
  property bool menuOpen: false
  function close() { menuOpen = false }
  readonly property string configRoot: Quickshell.env("XDG_CONFIG_HOME") || (Quickshell.env("HOME") + "/.config")
  readonly property string wilcoCommand: "\"$(command -v wilco || echo $HOME/.local/bin/wilco)\""
  function wilco(args) {
    root.menuOpen = false
    root.bar.run(root.wilcoCommand + " " + args)
  }

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  FileView {
    path: Quickshell.env("XDG_RUNTIME_DIR") + "/wilco.menu"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: { var n = M.note(text()); root.menuFace = n.face; root.menuFrees = n.frees }
    onLoadFailed: { root.menuFace = ""; root.menuFrees = "" }
  }

  FileView {
    path: root.configRoot + "/hypr/autostart.lua"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: root.startsWithComputer = M.startsWithComputer(text())
    onLoadFailed: root.startsWithComputer = false
  }

  FileView {
    path: root.configRoot + "/hypr/bindings.lua"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: { root.askKeys = M.shortcut(text(), "ask"); root.talkKeys = M.shortcut(text(), "talk") }
    onLoadFailed: { root.askKeys = ""; root.talkKeys = "" }
  }

  FileView {
    path: Quickshell.env("XDG_RUNTIME_DIR") + "/wilco.state"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: root.appState = text().trim() || "off"
    onLoadFailed: root.appState = "off"
  }

  FileView {
    path: Quickshell.env("XDG_RUNTIME_DIR") + "/wilco.desk"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: root.deskUp = M.desk(text())
    onLoadFailed: root.deskUp = false
  }

  FileView {
    path: Quickshell.env("XDG_RUNTIME_DIR") + "/wilco.call"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: { var c = M.call(text()); root.callWho = c.who; root.callMuted = c.muted }
    onLoadFailed: { root.callWho = ""; root.callMuted = false }
  }

  FileView {
    path: Quickshell.env("XDG_RUNTIME_DIR") + "/wilco.line"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: root.appLine = text().trim()
    onLoadFailed: root.appLine = ""
  }

  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: ""
    hasVisualContent: true
    fixedWidth: Math.round(W.W * root.scaleBy) + Style.space(12)
    dimmed: root.appState === "off"
    tooltipText: root.onCall
      ? strings.t("tooltip.call").arg(root.callWho || "Wilco") + (root.callMuted ? "\n" + strings.t("tooltip.muted") : "")
      : root.appState !== "off" && root.appLine !== ""
      ? root.appLine + "\n" + strings.t("tooltip.hint")
      : strings.t("tooltip." + root.appState)
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.LeftButton) root.wilco("toggle")
      else if (mouseButton === Qt.RightButton) root.menuOpen = !root.menuOpen
    }
  }

  Item {
    id: mark
    anchors.centerIn: button
    width: W.W * root.scaleBy
    height: root.markHeight
    opacity: root.appState === "off" ? 0.45 : 1

    // a small lift and tilt, back and forth, only while working
    property real lift: 0
    SequentialAnimation on lift {
      running: root.working && Style.duration(700) > 0
      loops: Animation.Infinite
      NumberAnimation { to: 2.5; duration: Style.duration(700); easing.type: Easing.InOutSine }
      NumberAnimation { to: 0; duration: Style.duration(700); easing.type: Easing.InOutSine }
      onStopped: mark.lift = 0
    }

    Shape {
      anchors.fill: parent
      transform: [
        Rotation { origin.x: mark.width / 2; origin.y: mark.height / 2; angle: mark.lift * -1.6 },
        Translate { y: -mark.lift * root.scaleBy }
      ]
      preferredRendererType: Shape.CurveRenderer
      ShapePath {
        fillColor: root.onCall ? Commons.Color.urgent : root.working ? Commons.Color.accent : (root.bar ? root.bar.barForeground : Commons.Color.foreground)
        fillRule: ShapePath.WindingFill
        strokeColor: "transparent"
        PathPolyline {
          path: W.POINTS.map(function(p) { return Qt.point((p[0] - W.X) * root.scaleBy, (p[1] - W.Y) * root.scaleBy) })
        }
      }
    }
  }

  // one row of the menu: an icon, the words, and what is to its right
  component MenuRow: Rectangle {
    id: row
    property string glyph: ""
    property string label: ""
    property string trail: ""
    property bool isSwitch: false
    property bool on: false
    signal triggered()
    width: parent ? parent.width : 0
    height: visible ? Style.spacing.popupRowHeight : 0
    radius: Style.cornerRadius
    color: rowMouse.containsMouse ? Style.hoverFill : "transparent"

    Text {
      id: icon
      anchors.verticalCenter: parent.verticalCenter
      anchors.left: parent.left
      anchors.leftMargin: Style.spacing.controlPaddingX
      width: Style.font.body * 1.4
      textFormat: Text.PlainText
      text: row.glyph
      color: Commons.Color.popups.text
      font.family: Style.font.family
      font.pixelSize: Style.font.body
    }
    Text {
      anchors.verticalCenter: parent.verticalCenter
      anchors.left: icon.right
      anchors.right: trailText.left
      anchors.rightMargin: Style.space(8)
      elide: Text.ElideRight
      textFormat: Text.PlainText
      text: row.label
      color: Commons.Color.popups.text
      font.family: Style.font.family
      font.pixelSize: Style.font.body
    }
    Text {
      id: trailText
      visible: !row.isSwitch
      anchors.verticalCenter: parent.verticalCenter
      anchors.right: parent.right
      anchors.rightMargin: Style.spacing.controlPaddingX
      textFormat: Text.PlainText
      text: row.trail
      opacity: 0.6
      color: Commons.Color.popups.text
      font.family: Style.font.family
      font.pixelSize: Style.font.caption
    }
    ToggleSwitch {
      visible: row.isSwitch
      anchors.verticalCenter: parent.verticalCenter
      anchors.right: parent.right
      anchors.rightMargin: Style.spacing.controlPaddingX
      checked: row.on
      interactive: false
    }
    MouseArea {
      id: rowMouse
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onClicked: row.triggered()
    }
  }

  component Hairline: Rectangle {
    width: parent ? parent.width : 0
    height: 1
    opacity: 0.15
    color: Commons.Color.popups.text
  }

  PopupCard {
    id: menu
    anchorItem: root
    bar: root.bar
    owner: root
    open: root.menuOpen
    padding: Style.space(6)
    contentWidth: menu.fittedContentWidth(Style.space(268))
    contentHeight: menu.fittedContentHeight(column.implicitHeight)

    Column {
      id: column
      width: parent.width
      spacing: Style.space(2)
      focus: root.menuOpen
      Keys.onEscapePressed: root.close()

      // who answers, and the live line
      Item {
        width: parent.width
        height: Style.space(52)
        Item {
          id: faceBox
          anchors.verticalCenter: parent.verticalCenter
          anchors.left: parent.left
          anchors.leftMargin: Style.space(8)
          width: Style.space(32)
          height: width
          Image {
            id: face
            anchors.fill: parent
            visible: false
            source: root.menuFace === "" ? "" : "file://" + root.menuFace
            sourceSize.width: Math.ceil(width * Screen.devicePixelRatio)
            sourceSize.height: Math.ceil(height * Screen.devicePixelRatio)
            fillMode: Image.PreserveAspectCrop
            asynchronous: true
          }
          Item {
            id: disc
            anchors.fill: parent
            visible: false
            layer.enabled: true
            Rectangle { anchors.fill: parent; radius: width / 2; color: "black" }
          }
          MultiEffect {
            anchors.fill: parent
            visible: face.status === Image.Ready
            source: face
            maskEnabled: true
            maskSource: disc
            maskThresholdMin: 0.5
            maskSpreadAtMin: 1.0
          }
          // no face known: the wing
          Shape {
            visible: face.status !== Image.Ready
            anchors.centerIn: parent
            width: W.W * 0.4
            height: W.H * 0.4
            preferredRendererType: Shape.CurveRenderer
            ShapePath {
              fillColor: Commons.Color.popups.text
              strokeColor: "transparent"
              PathPolyline { path: W.POINTS.map(function(p) { return Qt.point((p[0] - W.X) * 0.4, (p[1] - W.Y) * 0.4) }) }
            }
          }
        }
        Column {
          anchors.verticalCenter: parent.verticalCenter
          anchors.left: faceBox.right
          anchors.leftMargin: Style.space(10)
          anchors.right: parent.right
          Text {
            textFormat: Text.PlainText
            text: "Wilco"
            color: Commons.Color.popups.text
            font.family: Style.font.family
            font.pixelSize: Style.font.body
            font.bold: true
          }
          Text {
            width: parent.width
            elide: Text.ElideRight
            textFormat: Text.PlainText
            text: root.appState === "off" ? strings.t("menu.off") : (root.appLine || strings.t("menu.ready"))
            opacity: 0.6
            color: Commons.Color.popups.text
            font.family: Style.font.family
            font.pixelSize: Style.font.caption
          }
        }
      }
      Hairline {}
      // during a call: the call's own controls first
      MenuRow {
        visible: root.onCall
        glyph: root.callMuted ? "\u{F036C}" : "\u{F036D}"
        label: root.callMuted ? strings.t("menu.unmute") : strings.t("menu.mute")
        onTriggered: root.wilco(root.callMuted ? "call unmute" : "call mute")
      }
      MenuRow { visible: root.onCall; glyph: "\u{F03F5}"; label: strings.t("menu.hangup"); onTriggered: root.wilco("call hangup") }
      Hairline { visible: root.onCall }
      // while the private desk is up: a way to end it from anywhere
      MenuRow { visible: root.deskUp && root.appState !== "off"; glyph: "\u{F0379}"; label: strings.t("menu.desk.stop"); onTriggered: root.wilco("desk stop") }
      Hairline { visible: root.deskUp && root.appState !== "off" }
      MenuRow { glyph: "\u{F0365}"; label: strings.t("menu.ask"); trail: root.askKeys; onTriggered: root.wilco("toggle") }
      MenuRow { glyph: "\u{F0616}"; label: strings.t("menu.open"); onTriggered: root.wilco("open") }
      MenuRow { glyph: "\u{F147D}"; label: strings.t("menu.talk"); trail: root.talkKeys; onTriggered: root.wilco("talk") }
      Hairline {}
      MenuRow {
        visible: root.appState !== "off"
        glyph: "\u{F0425}"
        label: strings.t("menu.unload")
        trail: root.menuFrees
        onTriggered: root.wilco("unload-all")
      }
      MenuRow {
        glyph: "\u{F0594}"
        label: strings.t("menu.autostart")
        isSwitch: true
        on: root.startsWithComputer
        // the switch follows the file once the app has changed it
        onTriggered: root.wilco("autostart " + (root.startsWithComputer ? "off" : "on"))
      }
      MenuRow { glyph: "\u{F08BB}"; label: strings.t("menu.settings"); onTriggered: root.wilco("open settings") }
      Hairline { visible: root.appState !== "off" }
      MenuRow {
        visible: root.appState !== "off"
        glyph: "\u{F0156}"
        label: strings.t("menu.quit")
        trail: strings.t("menu.quit.frees")
        onTriggered: root.wilco("quit")
      }
    }
  }
}
