// 只读显示器模式与目标进程文档窗口所在显示器的诊断工具。
// swiftc -O -o <tmp>/m6-display-mode scripts/m6_display_mode.swift
// <tmp>/m6-display-mode [pid]
// 输出 aline-m6-display-mode/v1；不读取窗口内容，也不改变任何显示设置。
import CoreGraphics
import Foundation

let schema = "aline-m6-display-mode/v1"

func emit(_ payload: [String: Any]) {
    let data = try! JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data("\n".utf8))
}

func activeDisplays() -> [[String: Any]] {
    var count: UInt32 = 0
    CGGetActiveDisplayList(0, nil, &count)
    var ids = [CGDirectDisplayID](repeating: 0, count: Int(count))
    CGGetActiveDisplayList(count, &ids, &count)
    let main = CGMainDisplayID()
    return ids.prefix(Int(count)).map { id in
        let mode = CGDisplayCopyDisplayMode(id)
        let bounds = CGDisplayBounds(id)
        return [
            "display_id": Int(id),
            "is_main": id == main,
            "width": mode?.width ?? 0,
            "height": mode?.height ?? 0,
            "pixel_width": mode?.pixelWidth ?? 0,
            "pixel_height": mode?.pixelHeight ?? 0,
            "refresh_hz": mode?.refreshRate ?? 0,
            "bounds_x": bounds.origin.x,
            "bounds_y": bounds.origin.y,
            "bounds_width": bounds.size.width,
            "bounds_height": bounds.size.height,
        ]
    }
}

func ownerPid(_ window: [String: Any]) -> Int32? {
    let key = kCGWindowOwnerPID as String
    if let value = window[key] as? Int32 { return value }
    if let value = window[key] as? Int { return Int32(value) }
    if let value = window[key] as? NSNumber { return value.int32Value }
    return nil
}

func documentWindow(_ pid: Int32) -> [String: Any]? {
    let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    let rows = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] ?? []
    for row in rows where ownerPid(row) == pid
        && (row[kCGWindowLayer as String] as? Int) == 0 {
        guard let bounds = row[kCGWindowBounds as String] as? [String: Any],
              let x = bounds["X"] as? Double,
              let y = bounds["Y"] as? Double,
              let width = bounds["Width"] as? Double,
              let height = bounds["Height"] as? Double,
              width >= 320, height >= 240 else { continue }
        return [
            "window_id": row[kCGWindowNumber as String] as? Int ?? 0,
            "x": x, "y": y, "width": width, "height": height,
        ]
    }
    return nil
}

let pid = CommandLine.arguments.count > 1 ? Int32(CommandLine.arguments[1]) ?? 0 : 0
let displays = activeDisplays()
var payload: [String: Any] = ["schema": schema, "pid": Int(pid), "displays": displays]
// 只取最后一次人机输入距今的秒数，不采集按键或鼠标事件。
payload["idle_seconds"] = CGEventSource.secondsSinceLastEventType(
    .hidSystemState, eventType: CGEventType(rawValue: ~0)!)
if pid > 0, let window = documentWindow(pid),
   let x = window["x"] as? Double, let y = window["y"] as? Double,
   let width = window["width"] as? Double, let height = window["height"] as? Double {
    let center = CGPoint(x: x + width / 2, y: y + height / 2)
    let containing = displays.first { display in
        guard let bx = display["bounds_x"] as? Double,
              let by = display["bounds_y"] as? Double,
              let bw = display["bounds_width"] as? Double,
              let bh = display["bounds_height"] as? Double else { return false }
        return CGRect(x: bx, y: by, width: bw, height: bh).contains(center)
    }
    payload["window"] = window
    payload["window_display_id"] = containing?["display_id"] ?? 0
}
emit(payload)