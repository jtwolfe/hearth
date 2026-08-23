import QtQuick

Item {
  id: root
  property real iconSize: 16
  property color color: "#e8e6e1"
  property color ember: "#c17b5a"
  property bool badge: false
  implicitWidth: iconSize
  implicitHeight: iconSize

  Canvas {
    id: canvas
    anchors.fill: parent
    onPaint: {
      var ctx = getContext("2d")
      ctx.reset()
      var s = width
      ctx.strokeStyle = root.color
      ctx.lineWidth = Math.max(1.4, s * 0.08)
      ctx.lineJoin = "round"
      ctx.beginPath()
      ctx.moveTo(s * 0.22, s * 0.48)
      ctx.lineTo(s * 0.5, s * 0.22)
      ctx.lineTo(s * 0.78, s * 0.48)
      ctx.lineTo(s * 0.78, s * 0.78)
      ctx.quadraticCurveTo(s * 0.78, s * 0.86, s * 0.7, s * 0.86)
      ctx.lineTo(s * 0.3, s * 0.86)
      ctx.quadraticCurveTo(s * 0.22, s * 0.86, s * 0.22, s * 0.78)
      ctx.closePath()
      ctx.stroke()
      ctx.fillStyle = root.badge ? root.ember : root.color
      ctx.beginPath()
      ctx.arc(s * 0.5, s * 0.64, s * 0.08, 0, Math.PI * 2)
      ctx.fill()
    }
    onWidthChanged: requestPaint()
    onHeightChanged: requestPaint()
    Connections {
      target: root
      function onColorChanged() { canvas.requestPaint() }
      function onBadgeChanged() { canvas.requestPaint() }
      function onEmberChanged() { canvas.requestPaint() }
    }
  }
}
