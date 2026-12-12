// macOS 独立夹具窗口的 WindowServer 帧时间诊断。
// 用法：swiftc -O -parse-as-library scripts/m6_window_frames.swift -o <tmp>/m6-window-frames
//      <tmp>/m6-window-frames <pid> <CGWindowID|0> <m6-sck-smoke-*.md> <seconds> <evidence>/frames
//          [--switch-source <窗口内X> <窗口内Y>]
//          [--observe-pid | --observe-display]
// displayTime 语义见 https://developer.apple.com/documentation/screencapturekit/scstreamframeinfo/displaytime
// 无操作时以 8 Hz 抽样 PNG。切换探针按报告刷新率保留内容指纹，采集结束后编码。
// 窗口内容时间需独立关联 Metal 事件，流无法发现传输前静默丢掉的帧。
import AppKit
import CoreGraphics
import CoreImage
import CoreMedia
import CryptoKit
import Darwin
import Foundation
import ImageIO
import ScreenCaptureKit
import UniformTypeIdentifiers

private let frameInterval: Int32 = 8
private let maxSavedFrames = 64
private let minImageIntervalNs: UInt64 = 400_000_000

private struct ProbeError: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

private func json(_ value: [String: Any]) throws -> Data {
    try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
}

private func outputDirectory(_ input: String) throws -> URL {
    let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        .appendingPathComponent("logs/validation", isDirectory: true)
        .standardizedFileURL
    let target = URL(fileURLWithPath: input, isDirectory: true).standardizedFileURL
    let parent = target.deletingLastPathComponent().resolvingSymlinksInPath()
    guard parent.path.hasPrefix(root.path + "/"),
          parent.path == target.deletingLastPathComponent().path else {
        throw ProbeError("证据目录父级必须直接位于 logs/validation 树内")
    }
    try FileManager.default.createDirectory(at: target, withIntermediateDirectories: false)
    return target
}

private func windowBounds(_ row: [String: Any]) -> CGRect? {
    guard let bounds = row[kCGWindowBounds as String] as? [String: Any],
          let x = bounds["X"] as? Double, let y = bounds["Y"] as? Double,
          let width = bounds["Width"] as? Double, let height = bounds["Height"] as? Double else { return nil }
    return CGRect(x: x, y: y, width: width, height: height)
}

private func onscreenWindow(pid: pid_t, windowID: CGWindowID, requireFrontmost: Bool = false) throws -> CGRect {
    let current = CGSessionCopyCurrentDictionary() as? [String: Any]
    guard current?["CGSSessionScreenIsLocked"] as? Bool != true,
          current?["kCGSSessionOnConsoleKey"] as? Bool == true,
          current?["kCGSessionLoginDoneKey"] as? Bool == true,
          let rows = CGWindowListCopyWindowInfo(
            [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID
          ) as? [[String: Any]] else {
        throw ProbeError("控制台未登录、锁屏或无法枚举在屏窗口")
    }
    let matches = rows.filter {
        $0[kCGWindowOwnerPID as String] as? pid_t == pid
            && $0[kCGWindowLayer as String] as? Int == 0
    }
    let documents = matches.filter { row in
        guard let bounds = windowBounds(row) else { return false }
        return bounds.width >= 320 && bounds.height >= 240
    }
    guard documents.count == 1, let row = documents.first,
          row[kCGWindowNumber as String] as? CGWindowID == windowID,
          let bounds = windowBounds(row), bounds.width <= 1920, bounds.height <= 1200 else {
        let windows = matches.map { ($0[kCGWindowNumber as String] ?? 0, windowBounds($0)) }
        throw ProbeError("夹具进程必须只有指定的一扇在屏文档窗口：\(windows)")
    }
    if requireFrontmost {
        guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid else {
            throw ProbeError("显示器流要求夹具窗口保持前台")
        }
        // 只核对在该夹具窗口之前的普通窗口几何，不读取其他窗口内容。
        let preceding = rows.prefix { $0[kCGWindowNumber as String] as? CGWindowID != windowID }
        guard !preceding.contains(where: {
            $0[kCGWindowLayer as String] as? Int == 0
                && ($0[kCGWindowAlpha as String] as? Double ?? 0) > 0
                && windowBounds($0)?.intersects(bounds) == true
        }) else {
            throw ProbeError("显示器流的夹具窗口被前方普通窗口遮挡")
        }
    }
    // 采集后可能出现较小的附属窗口，仍只统计在屏普通文档窗口。
    return bounds
}

private func displayForWindow(_ frame: CGRect) throws -> CGDirectDisplayID {
    var count: UInt32 = 0
    var id = CGDirectDisplayID()
    guard CGGetDisplaysWithRect(frame, 1, &id, &count) == .success, count == 1,
          CGDisplayBounds(id).contains(frame), CGDisplayIsActive(id) != 0,
          CGDisplayIsAsleep(id) == 0 else {
        throw ProbeError("夹具窗口须完全位于一台活动且清醒的显示器")
    }
    return id
}

private func singleWindowDisplayFilter(
    _ display: SCDisplay, window: SCWindow, windowFrame: CGRect, configuration: SCStreamConfiguration
) throws -> SCContentFilter {
    let bounds = CGDisplayBounds(display.displayID)
    guard bounds == display.frame, bounds.contains(windowFrame) else {
        throw ProbeError("显示器坐标与在屏夹具窗口不一致")
    }
    let filter = SCContentFilter(display: display, including: [window])
    if #available(macOS 14.2, *) { filter.includeMenuBar = false }
    if #available(macOS 15.2, *) {
        guard filter.includedWindows.map(\.windowID) == [window.windowID],
              filter.includedDisplays.map(\.displayID) == [display.displayID],
              filter.includedApplications.isEmpty else {
            throw ProbeError("显示器流的过滤范围并非唯一夹具窗口")
        }
    }
    // 显示器流使用相对该显示器原点的逻辑点；系统过滤范围仍是唯一夹具窗口。
    configuration.sourceRect = windowFrame.offsetBy(dx: -bounds.minX, dy: -bounds.minY)
    return filter
}

private func machNanoseconds(_ ticks: UInt64, _ timebase: mach_timebase_info_data_t) -> UInt64? {
    guard timebase.denom > 0 else { return nil }
    let quotient = UInt64(timebase.denom)
    let scale = UInt64(timebase.numer)
    let (whole, overflow) = (ticks / quotient).multipliedReportingOverflow(by: scale)
    guard !overflow else { return nil }
    let (value, carry) = whole.addingReportingOverflow((ticks % quotient) * scale / quotient)
    return carry ? nil : value
}

private struct ContentCrop {
    let width: Int
    let height: Int
    let bytes: Data

    init?(pixels: CVPixelBuffer) {
        guard CVPixelBufferGetPixelFormatType(pixels) == kCVPixelFormatType_32BGRA,
              CVPixelBufferLockBaseAddress(pixels, .readOnly) == kCVReturnSuccess else { return nil }
        defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddress(pixels) else { return nil }
        // 只取工具栏与正文首行；去除标题栏、侧栏与底栏的闲置动画。
        width = min(CVPixelBufferGetWidth(pixels), 640)
        let top = 33
        height = min(CVPixelBufferGetHeight(pixels), 195) - top
        guard height > 0 else { return nil }
        let stride = CVPixelBufferGetBytesPerRow(pixels)
        var copy = Data(capacity: width * 4 * height)
        for row in top ..< top + height {
            copy.append(base.advanced(by: row * stride).assumingMemoryBound(to: UInt8.self), count: width * 4)
        }
        bytes = copy
    }

    var sha256: String { SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined() }

    func save(to output: URL) -> Bool {
        guard let provider = CGDataProvider(data: bytes as CFData),
              let image = CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
                                  bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue)
                                      .union(.byteOrder32Little), provider: provider, decode: nil,
                                  shouldInterpolate: false, intent: .defaultIntent),
              let encoder = CGImageDestinationCreateWithURL(output as CFURL, UTType.png.identifier as CFString,
                                                            1, nil) else { return false }
        CGImageDestinationAddImage(encoder, image, nil)
        return CGImageDestinationFinalize(encoder)
    }
}

// 回调及所有可变采样状态都限定在同一串行队列，退出后才生成汇总。
private final class FrameProbe: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    let queue = DispatchQueue(label: "aline.m6.window-frame-probe")
    private let directory: URL
    private let timebase: mach_timebase_info_data_t
    private let context = CIContext()
    private var rows: [[String: Any]] = []
    private var statusCounts: [String: Int] = [:]
    private var lastDisplayNs: UInt64 = 0
    private var lastSavedNs: UInt64 = 0
    private var savedFrames = 0
    private var failures: [String] = []
    private let captureCrops: Bool
    private var crops: [String: ContentCrop] = [:]

    init(directory: URL, timebase: mach_timebase_info_data_t, captureCrops: Bool) {
        self.directory = directory
        self.timebase = timebase
        self.captureCrops = captureCrops
    }

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        queue.async { self.failures.append("ScreenCaptureKit 流中断：\(error)") }
    }

    func stream(
        _ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType
    ) {
        guard type == .screen else { return }
        let callbackNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        guard sample.isValid,
              let attachments = CMSampleBufferGetSampleAttachmentsArray(
                sample, createIfNecessary: false
              ) as? [[SCStreamFrameInfo: Any]],
              let frame = attachments.first,
              let rawStatus = frame[.status] as? Int,
              let status = SCFrameStatus(rawValue: rawStatus) else {
            statusCounts["invalid", default: 0] += 1
            return
        }
        let statusName = String(describing: status)
        statusCounts[statusName, default: 0] += 1
        guard status == .complete else { return }
        guard let ticks = frame[.displayTime] as? UInt64, ticks != 0,
              let displayNs = machNanoseconds(ticks, timebase),
              displayNs > lastDisplayNs, displayNs <= callbackNs,
              let pixels = sample.imageBuffer else {
            failures.append("完整帧缺少有效像素或同钟、递增的 WindowServer 显示时间")
            return
        }

        var row: [String: Any] = [
            "index": rows.count, "display_mach_ticks": ticks, "display_ns": displayNs,
            "callback_ns": callbackNs, "width_px": CVPixelBufferGetWidth(pixels),
            "height_px": CVPixelBufferGetHeight(pixels),
        ]
        let ptsSeconds = sample.presentationTimeStamp.seconds
        if ptsSeconds.isFinite { row["sample_pts_seconds"] = ptsSeconds }
        if let rects = frame[.dirtyRects] as? [CGRect] { row["dirty_rects"] = rects.count }
        if captureCrops {
            guard let crop = ContentCrop(pixels: pixels) else {
                failures.append("无法读取 BGRA 内容区")
                return
            }
            let fingerprint = crop.sha256
            row["content_sha256"] = fingerprint
            if crops[fingerprint] == nil && crops.count < maxSavedFrames { crops[fingerprint] = crop }
            row["content_ready_ns"] = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        } else if savedFrames < maxSavedFrames && displayNs - lastSavedNs >= minImageIntervalNs {
            let name = String(format: "frame-%03d.png", rows.count)
            if savePNG(pixels, as: name) {
                row["image"] = name
                row["png_ready_ns"] = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
                savedFrames += 1
                lastSavedNs = displayNs
            } else {
                failures.append("无法保存抽样帧 \(name)")
            }
        }
        rows.append(row)
        lastDisplayNs = displayNs
    }

    private func savePNG(_ pixels: CVPixelBuffer, as name: String) -> Bool {
        let image = CIImage(cvPixelBuffer: pixels)
        guard let cgImage = context.createCGImage(image, from: image.extent),
              let encoder = CGImageDestinationCreateWithURL(
                directory.appendingPathComponent(name) as CFURL, UTType.png.identifier as CFString,
                1, nil
              ) else { return false }
        CGImageDestinationAddImage(encoder, cgImage, nil)
        return CGImageDestinationFinalize(encoder)
    }

    func snapshot() -> (rows: [[String: Any]], counts: [String: Int], failures: [String]) {
        queue.sync {
            for (fingerprint, crop) in crops {
                if !crop.save(to: directory.appendingPathComponent("content-\(fingerprint).png")) {
                    failures.append("无法写出内容区 \(fingerprint)")
                }
            }
            return (rows, statusCounts, failures)
        }
    }
}

private func postClick(pid: pid_t, windowID: CGWindowID, frame: CGRect, point: CGPoint) throws -> [[String: Any]] {
    guard CGPreflightPostEventAccess() else {
        throw ProbeError("当前进程缺少 macOS HID 事件投递权限")
    }
    guard frame.contains(point), NSWorkspace.shared.frontmostApplication?.processIdentifier == pid else {
        throw ProbeError("点击须命中前台测试窗口")
    }
    let source = CGEventSource(stateID: .hidSystemState)
    var rows: [[String: Any]] = []
    for kind: CGEventType in [.mouseMoved, .leftMouseDown, .leftMouseUp] {
        if kind != .leftMouseUp {
            guard NSWorkspace.shared.frontmostApplication?.processIdentifier == pid,
                  try onscreenWindow(pid: pid, windowID: windowID) == frame else {
                throw ProbeError("投递期间测试窗口失去前台或几何变化")
            }
        }
        guard let event = CGEvent(mouseEventSource: source, mouseType: kind,
                                  mouseCursorPosition: point, mouseButton: .left) else {
            throw ProbeError("无法构建原生鼠标事件")
        }
        let start = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        event.timestamp = start
        // 定向发送只进入已核验的夹具进程，避开系统采集指示器及全局鼠标路由。
        event.postToPid(pid)
        let end = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        rows.append(["event_type": kind.rawValue, "timestamp_ns": event.timestamp,
                     "post_before_ns": start, "post_after_ns": end])
        if kind != .leftMouseUp { Thread.sleep(forTimeInterval: 0.05) }
    }
    return rows
}

// 只监听隔离测试进程的原生事件，只记录类型与单调时钟。
private final class ProcessEventTap: @unchecked Sendable {
    private let pid: pid_t
    private let lock = NSLock()
    private let startup = DispatchSemaphore(value: 0)
    private let ended = DispatchSemaphore(value: 0)
    private var loop: CFRunLoop?
    private var events: [[String: UInt64]] = []
    private var failed = false

    init(pid: pid_t) { self.pid = pid }

    func start() throws {
        guard CGPreflightListenEventAccess() else { throw ProbeError("缺少 macOS 事件监听权限") }
        DispatchQueue(label: "aline.m6.pid-event-observation").async { self.run() }
        startup.wait()
        guard lock.withLock({ loop != nil }) else { throw ProbeError("无法创建仅绑定测试 PID 的事件监听器") }
    }

    private func run() {
        defer { ended.signal() }
        let mask: CGEventMask = (1 << CGEventType.leftMouseDown.rawValue)
            | (1 << CGEventType.leftMouseUp.rawValue) | (1 << CGEventType.scrollWheel.rawValue)
            | (1 << CGEventType.keyDown.rawValue) | (1 << CGEventType.keyUp.rawValue)
        let callback: CGEventTapCallBack = { _, type, event, context in
            if let context {
                let tap = Unmanaged<ProcessEventTap>.fromOpaque(context).takeUnretainedValue()
                tap.record(type: type, event: event)
            }
            return Unmanaged.passUnretained(event)
        }
        guard let tap = CGEvent.tapCreateForPid(pid: pid, place: .headInsertEventTap, options: .listenOnly,
                                              eventsOfInterest: mask, callback: callback,
                                              userInfo: Unmanaged.passUnretained(self).toOpaque()),
              let source = CFMachPortCreateRunLoopSource(kCFAllocatorDefault, tap, 0) else {
            startup.signal()
            return
        }
        let current = CFRunLoopGetCurrent()
        CFRunLoopAddSource(current, source, CFRunLoopMode.defaultMode)
        CGEvent.tapEnable(tap: tap, enable: true)
        lock.withLock { loop = current }
        startup.signal()
        CFRunLoopRun()
        CGEvent.tapEnable(tap: tap, enable: false)
        CFRunLoopRemoveSource(current, source, CFRunLoopMode.defaultMode)
    }

    private func record(type: CGEventType, event: CGEvent) {
        let observed = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        lock.withLock {
            switch type {
            case .leftMouseDown, .leftMouseUp, .scrollWheel, .keyDown, .keyUp:
                guard events.count < 512 else { failed = true; return }
                events.append(["event_type": UInt64(type.rawValue), "timestamp_ns": event.timestamp,
                               "observed_uptime_ns": observed])
            case .tapDisabledByTimeout, .tapDisabledByUserInput:
                failed = true
            default:
                break
            }
        }
    }

    func stop() -> (events: [[String: UInt64]], failed: Bool) {
        if let current = lock.withLock({ loop }) {
            CFRunLoopStop(current)
            ended.wait()
            lock.withLock { loop = nil }
        }
        return lock.withLock { (events, failed) }
    }
}

@main
private struct WindowFrameProbe {
    static func main() async {
        do {
            try await run(CommandLine.arguments)
        } catch {
            FileHandle.standardError.write(Data("\(error)\n".utf8))
            exit(1)
        }
    }

    private static func run(_ args: [String]) async throws {
        if Array(args.dropFirst()) == ["--preflight"] {
            let state = ["screen_capture_access": CGPreflightScreenCaptureAccess(),
                         "event_post_access": CGPreflightPostEventAccess(),
                         "event_listen_access": CGPreflightListenEventAccess()]
            FileHandle.standardOutput.write(try json(state))
            FileHandle.standardOutput.write(Data("\n".utf8))
            return
        }
        let displayBacked = args.count == 7 && args[6] == "--observe-display"
        let observe = displayBacked || (args.count == 7 && args[6] == "--observe-pid")
        guard args.count == 6 || args.count == 9 || observe, let pid = pid_t(args[1]), pid > 0,
              let requestedWindow = CGWindowID(args[2]),
              args[3].hasPrefix("m6-sck-smoke-"), args[3].hasSuffix(".md"), !args[3].contains("/"),
              let seconds = UInt64(args[4]), (1...12).contains(seconds) else {
            throw ProbeError("需要 pid、窗口号、合成夹具名、1～12 秒和全新证据子目录")
        }
        guard CGPreflightScreenCaptureAccess() else {
            throw ProbeError("未授予屏幕录制权限")
        }
        let content = try await SCShareableContent.excludingDesktopWindows(
            true, onScreenWindowsOnly: true
        )
        let matches = content.windows.filter { $0.owningApplication?.processID == pid && $0.windowLayer == 0 }
        guard matches.count == 1, let window = matches.first, window.isOnScreen,
              (requestedWindow == 0 || window.windowID == requestedWindow), window.title == args[3] else {
            throw ProbeError("ScreenCaptureKit 窗口所有者、窗口号或夹具标题不匹配")
        }
        let windowID = window.windowID
        let initialFrame = try onscreenWindow(pid: pid, windowID: windowID, requireFrontmost: displayBacked)
        let click: CGPoint?
        if args.count == 9 {
            guard args[6] == "--switch-source", let x = Double(args[7]), let y = Double(args[8]),
                  x.isFinite, y.isFinite, (0 ..< initialFrame.width).contains(x),
                  (0 ..< initialFrame.height).contains(y), seconds >= 2 else {
                throw ProbeError("需要 --switch-source <窗口内X> <窗口内Y> 和至少两秒录制")
            }
            guard CGPreflightPostEventAccess() else {
                throw ProbeError("当前进程缺少 macOS HID 事件投递权限")
            }
            click = CGPoint(x: initialFrame.minX + x, y: initialFrame.minY + y)
        } else {
            click = nil
        }
        let display = try displayForWindow(initialFrame)
        var timebase = mach_timebase_info_data_t()
        guard mach_timebase_info(&timebase) == KERN_SUCCESS, timebase.denom > 0 else {
            throw ProbeError("无法取得 Mach 时间基")
        }
        let directory = try outputDirectory(args[5])
        let config = SCStreamConfiguration()
        let filter: SCContentFilter
        if displayBacked {
            guard let captureDisplay = content.displays.first(where: { $0.displayID == display }) else {
                throw ProbeError("ScreenCaptureKit 未找到夹具窗口所在显示器")
            }
            filter = try singleWindowDisplayFilter(captureDisplay, window: window, windowFrame: initialFrame,
                                                   configuration: config)
        } else {
            filter = SCContentFilter(desktopIndependentWindow: window)
        }
        let mode = CGDisplayCopyDisplayMode(display)
        let refresh = mode?.refreshRate ?? 0
        let captureCrops = click != nil || observe
        guard !captureCrops || (30 ... 240).contains(refresh) else {
            throw ProbeError("动作采集要求可读取实际显示刷新率")
        }
        let rate = captureCrops ? Int32(refresh.rounded(.up)) : frameInterval
        config.width = Int(initialFrame.width.rounded())
        config.height = Int(initialFrame.height.rounded())
        config.minimumFrameInterval = CMTime(value: 1, timescale: rate)
        config.pixelFormat = kCVPixelFormatType_32BGRA
        config.queueDepth = 4
        config.showsCursor = false
        config.capturesAudio = false
        if #available(macOS 14.0, *) { config.ignoreShadowsSingleWindow = true }

        let probe = FrameProbe(directory: directory, timebase: timebase, captureCrops: captureCrops)
        let stream = SCStream(filter: filter, configuration: config, delegate: probe)
        try stream.addStreamOutput(probe, type: .screen, sampleHandlerQueue: probe.queue)
        let eventTap = observe ? ProcessEventTap(pid: pid) : nil
        try eventTap?.start()
        defer { _ = eventTap?.stop() }
        let startedNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        try await stream.startCapture()
        let readyNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        try json(["ready_ns": readyNs, "pid": pid, "window_id": windowID])
            .write(to: directory.appendingPathComponent("ready.json"), options: .withoutOverwriting)
        if let click {
            try await Task.sleep(nanoseconds: 600_000_000)
            let events = try postClick(pid: pid, windowID: windowID, frame: initialFrame, point: click)
            try json(["operation": "switch-source", "pid": pid, "window_id": windowID,
                      "clock": "CLOCK_UPTIME_RAW", "delivery": "CGEvent.postToPid", "events": events])
                .write(to: directory.appendingPathComponent("operation.json"), options: .withoutOverwriting)
            try await Task.sleep(nanoseconds: seconds * 1_000_000_000 - 600_000_000)
        } else {
            try await Task.sleep(nanoseconds: seconds * 1_000_000_000)
        }
        try await stream.stopCapture()
        let stoppedNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        if let eventTap {
            let observation = eventTap.stop()
            try json(["schema": "aline-m6-pid-event-observation/v1", "pid": pid, "window_id": windowID,
                      "clock": "CLOCK_UPTIME_RAW", "events": observation.events, "failed": observation.failed])
                .write(to: directory.appendingPathComponent("events.json"), options: .withoutOverwriting)
        }
        let (rows, counts, captureFailures) = probe.snapshot()
        var failures = captureFailures
        do {
            let finalFrame = try onscreenWindow(pid: pid, windowID: windowID, requireFrontmost: displayBacked)
            guard try displayForWindow(finalFrame) == display, finalFrame == initialFrame else {
                throw ProbeError("采样期间窗口几何或显示器发生变化")
            }
        } catch {
            failures.append(String(describing: error))
        }
        if rows.isEmpty { failures.append("没有完整帧") }
        let result: [String: Any] = [
            "schema": "aline-m6-windowserver-frames/v1", "pid": pid, "window_id": windowID,
            "fixture_title": args[3], "clock": "CLOCK_UPTIME_RAW", "capture_started_ns": startedNs,
            "capture_ready_ns": readyNs, "capture_stopped_ns": stoppedNs,
            "timebase_numer": timebase.numer, "timebase_denom": timebase.denom,
            "frame_clock": "SCStreamFrameInfo.displayTime", "minimum_frame_interval_ns": 1_000_000_000 / Int(rate),
            "capture_scope": displayBacked ? "display-including-single-window" : "desktop-independent-window",
            "source_rect_points": displayBacked ? [config.sourceRect.minX, config.sourceRect.minY,
                                                    config.sourceRect.width, config.sourceRect.height] : [],
            "display_id": display, "display_refresh_hz": refresh,
            "display_width_px": CGDisplayPixelsWide(display),
            "display_height_px": CGDisplayPixelsHigh(display),
            "window_geometry_points": [initialFrame.minX, initialFrame.minY, initialFrame.width, initialFrame.height],
            "received_status_counts": counts, "complete_frames": rows,
            "sampled_image_count": rows.filter { $0["image"] != nil }.count,
            "implicit_drops_observable": false, "failures": failures,
        ]
        try json(result).write(to: directory.appendingPathComponent("frames.json"), options: .withoutOverwriting)
        if !failures.isEmpty { throw ProbeError(failures.joined(separator: "\n")) }
    }
}
