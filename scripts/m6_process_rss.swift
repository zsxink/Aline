// 采样一个 Aline 进程及同一可执行文件的直接子进程的常驻字节。
// swiftc -O scripts/m6_process_rss.swift -o <tmp>/m6-process-rss
// <tmp>/m6-process-rss <pid> <seconds> > <evidence>/rss.json
// 可选第三个参数为停机文件：被测应用正常退出时允许在固定时长前结束采样，
// 不把“应用已退出”记成采样失败；否则仍必须保留失败。
import Darwin
import Foundation

// 3.2 短命子进程诊断可显式请求 0.5ms；只作交错证明，不与低频计时对照混用。
private let intervalNs: UInt64 = CommandLine.arguments.count == 5 && CommandLine.arguments[4] == "--fast"
    ? 500_000 : 10_000_000

private struct ProcessIdentity: Encodable, Equatable {
    let pid: pid_t
    let parentPid: pid_t
    let startedUnixUs: UInt64
}

private struct Observation: Encodable {
    let process: ProcessIdentity
    let residentBytes: UInt64
}

private struct Sample: Encodable {
    let startNs: UInt64
    let endNs: UInt64
    let application: Observation
    let matchingChildren: [Observation]
    let unavailableChildren: Int
}

private struct Report: Encodable {
    let schema = "aline-m6-sampled-rss/v1"
    let method = "libproc-PROC_PIDTASKALLINFO-resident-size"
    let clock = "CLOCK_UPTIME_RAW"
    let requestedIntervalNs: UInt64
    let samples: [Sample]
    let failures: [String]
}

private enum ProbeError: Error, CustomStringConvertible {
    case arguments
    case target

    var description: String {
        switch self {
        case .arguments: return "需要 Aline PID 和 1～60 秒的采样时长"
        case .target: return "无法确认受测 Aline 进程身份"
        }
    }
}

private func executablePath(_ pid: pid_t) -> String? {
    var buffer = [CChar](repeating: 0, count: 4096)
    let count = buffer.withUnsafeMutableBytes {
        proc_pidpath(pid, $0.baseAddress, UInt32($0.count))
    }
    guard count > 0, Int(count) <= buffer.count else { return nil }
    let bytes = buffer.prefix(Int(count)).prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }
    return String(bytes: bytes, encoding: .utf8)
}

private func readProcess(_ pid: pid_t) -> Observation? {
    var info = proc_taskallinfo()
    let size = Int32(MemoryLayout.size(ofValue: info))
    let count = withUnsafeMutablePointer(to: &info) {
        proc_pidinfo(pid, PROC_PIDTASKALLINFO, 0, $0, size)
    }
    guard count == size, info.pbsd.pbi_pid == UInt32(pid), info.pbsd.pbi_start_tvsec > 0,
          let parent = pid_t(exactly: info.pbsd.pbi_ppid), info.ptinfo.pti_resident_size > 0 else {
        return nil
    }
    let identity = ProcessIdentity(pid: pid, parentPid: parent,
        startedUnixUs: info.pbsd.pbi_start_tvsec * 1_000_000 + info.pbsd.pbi_start_tvusec)
    return Observation(process: identity, residentBytes: info.ptinfo.pti_resident_size)
}

private func collect(_ args: [String]) throws -> Report {
    guard (3...4).contains(args.count) || (args.count == 5 && args[4] == "--fast"), let pid = pid_t(args[1]), pid > 0,
          let seconds = UInt64(args[2]), (1...60).contains(seconds) else {
        throw ProbeError.arguments
    }
    let stopPath = args.count >= 4 ? args[3] : nil
    func stopRequested() -> Bool {
        guard let stopPath else { return false }
        return FileManager.default.fileExists(atPath: stopPath)
    }
    guard let executable = executablePath(pid), URL(fileURLWithPath: executable).lastPathComponent == "aline",
          let initial = readProcess(pid) else { throw ProbeError.target }

    var samples: [Sample] = []
    var failures: [String] = []
    var childPids = [pid_t](repeating: 0, count: 128)
    let stop = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + seconds * 1_000_000_000
    while clock_gettime_nsec_np(CLOCK_UPTIME_RAW) < stop {
        let start = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        guard let app = readProcess(pid), app.process == initial.process else {
            if stopRequested() { break }
            failures.append("采样结束前应用进程消失或身份改变")
            break
        }
        let count = childPids.withUnsafeMutableBytes {
            proc_listchildpids(pid, $0.baseAddress, Int32($0.count))
        }
        guard count >= 0, count < childPids.count else {
            failures.append("应用子进程列表不可读取或达到容量上限")
            break
        }
        var children: [Observation] = []
        var unavailable = 0
        for child in childPids.prefix(Int(count)) where child > 0 {
            guard let path = executablePath(child) else {
                unavailable += 1
                continue
            }
            guard path == executable else { continue }
            guard let observation = readProcess(child), observation.process.parentPid == pid else {
                unavailable += 1
                continue
            }
            children.append(observation)
        }
        let end = clock_gettime_nsec_np(CLOCK_UPTIME_RAW)
        samples.append(Sample(startNs: start, endNs: end, application: app,
            matchingChildren: children, unavailableChildren: unavailable))
        if end - start < intervalNs {
            Thread.sleep(forTimeInterval: Double(intervalNs - (end - start)) / 1_000_000_000)
        }
    }
    return Report(requestedIntervalNs: intervalNs, samples: samples, failures: failures)
}

do {
    let report = try collect(CommandLine.arguments)
    let encoder = JSONEncoder()
    encoder.keyEncodingStrategy = .convertToSnakeCase
    encoder.outputFormatting = [.sortedKeys]
    FileHandle.standardOutput.write(try encoder.encode(report))
    FileHandle.standardOutput.write(Data("\n".utf8))
    if !report.failures.isEmpty { exit(1) }
} catch {
    FileHandle.standardError.write(Data("\(error)\n".utf8))
    exit(1)
}
