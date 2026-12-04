// M5 任务 1.3 文件能力探针。
//
// 在真实文件系统上验证应用层路径发布所依赖的平台能力：
// 同卷排他移动（renamex_np + RENAME_EXCL）、既有目标拒绝、检查后目标抢占、
// 普通重命名的覆盖反例、仅大小写重命名、源身份改变、目录移动、
// 回收站成功与拒绝，以及跨卷重命名的拒绝条件。
//
// 由 scripts/probe_m5_file_capabilities.py 驱动；stdout 只输出一个 JSON 对象。
// 期望值写死在每项检查里，实际观察与期望不符即记为 fail；任一必需检查失败时
// 仍输出完整 JSON，并以退出码 1 结束，由驱动判定是否按 partial 记录。

import Darwin
import Foundation

/// renamex_np 的排他标志；SDK <sys/stdio.h> 中 RENAME_EXCL = 0x00000004。
let renameExclusive: UInt32 = 0x0000_0004

struct ProbeFailure: Error, CustomStringConvertible {
    let description: String
}

func failure(_ message: String) -> ProbeFailure {
    ProbeFailure(description: message)
}

/// 文件系统身份（设备号与 inode），对应 aline-source 的 FileIdentity。
struct Identity: Equatable {
    let device: UInt64
    let inode: UInt64

    var json: [String: Any] {
        ["device": device, "inode": inode]
    }
}

func identity(_ path: String) throws -> Identity {
    var info = stat()
    guard stat(path, &info) == 0 else {
        throw failure("stat 失败: \(path) errno=\(errno)")
    }
    return Identity(device: UInt64(info.st_dev), inode: UInt64(info.st_ino))
}

func contents(_ path: String) throws -> Data {
    guard let data = FileManager.default.contents(atPath: path) else {
        throw failure("读取文件失败: \(path)")
    }
    return data
}

func writeFile(_ path: String, _ text: String) throws {
    do {
        try Data(text.utf8).write(to: URL(fileURLWithPath: path))
    } catch {
        throw failure("写入文件失败: \(path): \(error)")
    }
}

func makeDirectory(_ path: String) throws {
    do {
        try FileManager.default.createDirectory(
            at: URL(fileURLWithPath: path),
            withIntermediateDirectories: true
        )
    } catch {
        throw failure("创建目录失败: \(path): \(error)")
    }
}

/// flags 为 0 时等价于普通 rename(2)；排他时要求目标不存在。
func move(_ from: String, _ to: String, exclusive: Bool) -> Int32 {
    renamex_np(from, to, exclusive ? renameExclusive : 0)
}

var checks: [[String: Any]] = []

func record(
    _ id: String,
    required: Bool,
    passed: Bool,
    detail: String,
    facts: [String: Any]
) {
    var entry: [String: Any] = [
        "id": id,
        "required": required,
        "status": passed ? "pass" : "fail",
        "detail": detail,
    ]
    if !facts.isEmpty {
        entry["facts"] = facts
    }
    checks.append(entry)
}

func check(
    _ id: String,
    required: Bool = true,
    _ body: () throws -> (passed: Bool, detail: String, facts: [String: Any])
) {
    do {
        let result = try body()
        record(
            id,
            required: required,
            passed: result.passed,
            detail: result.detail,
            facts: result.facts
        )
    } catch {
        record(id, required: required, passed: false, detail: "异常: \(error)", facts: [:])
    }
}

let arguments = CommandLine.arguments

func argumentValue(_ name: String) -> String? {
    guard let index = arguments.firstIndex(of: name), index + 1 < arguments.count else {
        return nil
    }
    return arguments[index + 1]
}

guard let root = argumentValue("--root") else {
    FileHandle.standardError.write(Data("缺少 --root 参数\n".utf8))
    exit(2)
}
let trashRoot = argumentValue("--trash-root") ?? root
let crossVolume = argumentValue("--cross-volume")
let token = "\(getpid())-\(Int(Date().timeIntervalSince1970 * 1000))"

let fileManager = FileManager.default
let aDirectory = root + "/a"
let bDirectory = root + "/b"

do {
    try makeDirectory(aDirectory)
    try makeDirectory(bDirectory)
    if trashRoot != root {
        try makeDirectory(trashRoot)
    }
} catch {
    FileHandle.standardError.write(Data("准备目录失败: \(error)\n".utf8))
    exit(2)
}

// 卷是否大小写不敏感：同一路径的小写形式能命中刚创建的文件。
let caseInsensitive: Bool
do {
    let probe = aDirectory + "/CaseProbe.tmp"
    try writeFile(probe, "case\n")
    caseInsensitive = fileManager.fileExists(atPath: aDirectory + "/caseprobe.tmp")
    try? fileManager.removeItem(atPath: probe)
} catch {
    caseInsensitive = false
}

check("same_volume_exclusive_move") {
    let source = aDirectory + "/move.md"
    let target = bDirectory + "/move.md"
    try writeFile(source, "# 移动\n")
    let fileBefore = try identity(source)
    let sourceParentBefore = try identity(aDirectory)
    let targetParentBefore = try identity(bDirectory)
    let result = move(source, target, exclusive: true)
    let error = errno
    let fileAfter = try? identity(target)
    let bytesAfter = try? contents(target)
    let sourceParentAfter = try? identity(aDirectory)
    let targetParentAfter = try? identity(bDirectory)
    let passed = result == 0
        && !fileManager.fileExists(atPath: source)
        && fileAfter == fileBefore
        && bytesAfter == Data("# 移动\n".utf8)
        && sourceParentAfter == sourceParentBefore
        && targetParentAfter == targetParentBefore
    let facts: [String: Any] = [
        "return_code": Int(result),
        "errno": Int(error),
        "file_identity_before": fileBefore.json,
        "file_identity_after": fileAfter?.json ?? [:],
        "bytes_preserved": bytesAfter == Data("# 移动\n".utf8),
        "source_parent_identity_unchanged": sourceParentAfter == sourceParentBefore,
        "target_parent_identity_unchanged": targetParentAfter == targetParentBefore,
    ]
    let outcome = result == 0 ? "rc=0" : "rc=\(result) errno=\(error)"
    return (
        passed,
        "同卷排他移动 \(outcome)；文件身份与两侧父目录身份均保持不变",
        facts
    )
}

check("existing_target_is_not_overwritten") {
    let source = aDirectory + "/keep-source.md"
    let target = bDirectory + "/keep-target.md"
    try writeFile(source, "source\n")
    try writeFile(target, "target\n")
    let sourceBefore = try identity(source)
    let targetBefore = try identity(target)
    let result = move(source, target, exclusive: true)
    let error = errno
    let sourceAfter = try? identity(source)
    let targetAfter = try? identity(target)
    let sourceBytes = try? contents(source)
    let targetBytes = try? contents(target)
    let passed = result == -1 && error == EEXIST
        && sourceAfter == sourceBefore
        && targetAfter == targetBefore
        && sourceBytes == Data("source\n".utf8)
        && targetBytes == Data("target\n".utf8)
    let facts: [String: Any] = [
        "return_code": Int(result),
        "errno": Int(error),
        "source_identity_unchanged": sourceAfter == sourceBefore,
        "target_identity_unchanged": targetAfter == targetBefore,
        "source_bytes_preserved": sourceBytes == Data("source\n".utf8),
        "target_bytes_preserved": targetBytes == Data("target\n".utf8),
    ]
    return (passed, "既有目标时 RENAME_EXCL 返回 EEXIST，双方字节与身份不变", facts)
}

check("target_created_after_check_is_refused") {
    let source = aDirectory + "/race.md"
    let target = bDirectory + "/race.md"
    try writeFile(source, "candidate\n")
    guard !fileManager.fileExists(atPath: target) else {
        throw failure("前置条件失败: 目标已存在")
    }
    // 模拟「检查目标不存在」之后、发布之前，竞争者创建了目标。
    try writeFile(target, "victim\n")
    let victimBefore = try identity(target)
    let result = move(source, target, exclusive: true)
    let error = errno
    let victimAfter = try? identity(target)
    let victimBytes = try? contents(target)
    let passed = result == -1 && error == EEXIST
        && victimAfter == victimBefore
        && victimBytes == Data("victim\n".utf8)
        && fileManager.fileExists(atPath: source)
    let facts: [String: Any] = [
        "return_code": Int(result),
        "errno": Int(error),
        "victim_identity_unchanged": victimAfter == victimBefore,
        "victim_bytes_preserved": victimBytes == Data("victim\n".utf8),
        "source_preserved": fileManager.fileExists(atPath: source),
    ]
    return (passed, "检查后创建的目标仍被 RENAME_EXCL 拒绝，抢占者字节未被覆盖", facts)
}

check("plain_rename_overwrites_existing_target") {
    let source = aDirectory + "/plain.md"
    let target = bDirectory + "/plain.md"
    try writeFile(source, "new\n")
    try writeFile(target, "old\n")
    let victimBefore = try identity(target)
    let result = move(source, target, exclusive: false)
    let error = errno
    let victimAfter = try? identity(target)
    let bytesAfter = try? contents(target)
    let passed = result == 0
        && bytesAfter == Data("new\n".utf8)
        && victimAfter != victimBefore
    let facts: [String: Any] = [
        "return_code": Int(result),
        "errno": Int(error),
        "victim_identity_replaced": victimAfter != victimBefore,
        "target_bytes": bytesAfter.map { String(decoding: $0, as: UTF8.self) } ?? "",
    ]
    return (
        passed,
        "反例：flags=0 的普通重命名直接覆盖既有目标，不能作为无覆盖发布",
        facts
    )
}

check("case_only_rename") {
    let source = aDirectory + "/CaseOnly.md"
    let target = aDirectory + "/caseonly.md"
    try writeFile(source, "case\n")
    let before = try identity(source)
    let result = move(source, target, exclusive: true)
    let error = errno
    var facts: [String: Any] = [
        "case_insensitive_volume": caseInsensitive,
        "exclusive_return_code": Int(result),
        "exclusive_errno": Int(error),
    ]
    if result == 0 {
        let after = try? identity(target)
        facts["exclusive_accepted"] = true
        facts["identity_preserved"] = after == before
        let passed = after == before
            && (try? contents(target)) == Data("case\n".utf8)
        return (passed, "RENAME_EXCL 直接接受仅大小写重命名，身份与字节保留", facts)
    }
    let plain = move(source, target, exclusive: false)
    let plainError = errno
    let after = try? identity(target)
    facts["exclusive_accepted"] = false
    facts["plain_return_code"] = Int(plain)
    facts["plain_errno"] = Int(plainError)
    facts["identity_preserved"] = after == before
    let passed = plain == 0
        && after == before
        && (try? contents(target)) == Data("case\n".utf8)
    return (
        passed,
        "RENAME_EXCL 拒绝仅大小写重命名；普通重命名完成改名且身份不变",
        facts
    )
}

check("replaced_source_identity_is_detectable") {
    let current = aDirectory + "/identity.md"
    let replacement = aDirectory + "/identity-next.md"
    try writeFile(current, "v1\n")
    try writeFile(replacement, "v2\n")
    let before = try identity(current)
    let result = move(replacement, current, exclusive: false)
    let error = errno
    let after = try? identity(current)
    let passed = result == 0
        && after != before
        && (try? contents(current)) == Data("v2\n".utf8)
    let facts: [String: Any] = [
        "return_code": Int(result),
        "errno": Int(error),
        "identity_before": before.json,
        "identity_after": after?.json ?? [:],
        "identity_changed": after != before,
    ]
    return (passed, "替换写入后源路径身份改变可检测，保存基线须复核身份", facts)
}

check("directory_move_preserves_identity") {
    let source = aDirectory + "/folder"
    let target = bDirectory + "/folder"
    try makeDirectory(source)
    try writeFile(source + "/child.md", "child\n")
    let directoryBefore = try identity(source)
    let childBefore = try identity(source + "/child.md")
    let sourceParentBefore = try identity(aDirectory)
    let targetParentBefore = try identity(bDirectory)
    let result = move(source, target, exclusive: true)
    let error = errno
    let directoryAfter = try? identity(target)
    let childAfter = try? identity(target + "/child.md")
    let sourceParentAfter = try? identity(aDirectory)
    let targetParentAfter = try? identity(bDirectory)
    let passed = result == 0
        && directoryAfter == directoryBefore
        && childAfter == childBefore
        && (try? contents(target + "/child.md")) == Data("child\n".utf8)
        && !fileManager.fileExists(atPath: source)
        && sourceParentAfter == sourceParentBefore
        && targetParentAfter == targetParentBefore
    let facts: [String: Any] = [
        "return_code": Int(result),
        "errno": Int(error),
        "directory_identity_preserved": directoryAfter == directoryBefore,
        "child_identity_preserved": childAfter == childBefore,
        "source_parent_identity_unchanged": sourceParentAfter == sourceParentBefore,
        "target_parent_identity_unchanged": targetParentAfter == targetParentBefore,
    ]
    return (passed, "整目录排他移动保留目录与子项身份，两侧父目录身份不变", facts)
}

check("trash_file_returns_resulting_url") {
    let path = trashRoot + "/trash-file-\(token).md"
    try writeFile(path, "trash\n")
    let before = try identity(path)
    var resulting: NSURL?
    try fileManager.trashItem(
        at: URL(fileURLWithPath: path),
        resultingItemURL: &resulting
    )
    guard let url = resulting as URL? else {
        throw failure("回收站未返回结果 URL")
    }
    // 清理探针放进回收站的条目，避免污染用户回收站。
    defer { try? fileManager.removeItem(at: url) }
    let after = try? identity(url.path)
    let bytes = try? contents(url.path)
    let passed = !fileManager.fileExists(atPath: path)
        && fileManager.fileExists(atPath: url.path)
        && after == before
        && bytes == Data("trash\n".utf8)
    let facts: [String: Any] = [
        "resulting_url": url.path,
        "identity_preserved": after == before,
        "bytes_preserved": bytes == Data("trash\n".utf8),
        "original_removed": !fileManager.fileExists(atPath: path),
    ]
    return (
        passed,
        "文件移入回收站并返回结果 URL，身份与字节保留；探针随后清理该条目",
        facts
    )
}

check("trash_directory_moves_contents") {
    let path = trashRoot + "/trash-dir-\(token)"
    try makeDirectory(path)
    try writeFile(path + "/child.md", "child\n")
    var resulting: NSURL?
    try fileManager.trashItem(
        at: URL(fileURLWithPath: path),
        resultingItemURL: &resulting
    )
    guard let url = resulting as URL? else {
        throw failure("回收站未返回结果 URL")
    }
    defer { try? fileManager.removeItem(at: url) }
    let child = url.appendingPathComponent("child.md")
    let passed = !fileManager.fileExists(atPath: path)
        && fileManager.fileExists(atPath: child.path)
        && (try? contents(child.path)) == Data("child\n".utf8)
    let facts: [String: Any] = [
        "resulting_url": url.path,
        "child_preserved": (try? contents(child.path)) == Data("child\n".utf8),
        "original_removed": !fileManager.fileExists(atPath: path),
    ]
    return (passed, "目录整体移入回收站，内部文件保留", facts)
}

check("trash_refuses_read_only_parent") {
    let directory = trashRoot + "/readonly-\(token)"
    try makeDirectory(directory)
    let path = directory + "/blocked.md"
    try writeFile(path, "blocked\n")
    guard chmod(directory, 0o555) == 0 else {
        throw failure("chmod 失败 errno=\(errno)")
    }
    defer { _ = chmod(directory, 0o755) }
    var refused = false
    var message = ""
    do {
        var resulting: NSURL?
        try fileManager.trashItem(
            at: URL(fileURLWithPath: path),
            resultingItemURL: &resulting
        )
    } catch {
        refused = true
        message = "\(error)"
    }
    _ = chmod(directory, 0o755)
    let stillThere = fileManager.fileExists(atPath: path)
    try? fileManager.removeItem(atPath: path)
    try? fileManager.removeItem(atPath: directory)
    let passed = refused && stillThere
    let facts: [String: Any] = [
        "refused": refused,
        "error": message,
        "file_preserved": stillThere,
    ]
    return (passed, "父目录只读时回收站拒绝移动，文件保留在原位", facts)
}

if let crossVolume {
    check("cross_volume_rename_is_refused") {
        let source = aDirectory + "/cross.md"
        let target = crossVolume + "/cross.md"
        try writeFile(source, "cross\n")
        let sourceBefore = try identity(source)
        let forward = move(source, target, exclusive: true)
        let forwardError = errno
        let reverseSource = crossVolume + "/cross-back.md"
        let reverseTarget = aDirectory + "/cross-back.md"
        try writeFile(reverseSource, "back\n")
        let reverseBefore = try identity(reverseSource)
        let reverse = move(reverseSource, reverseTarget, exclusive: true)
        let reverseError = errno
        let passed = forward == -1 && forwardError == EXDEV
            && (try? identity(source)) == sourceBefore
            && !fileManager.fileExists(atPath: target)
            && reverse == -1 && reverseError == EXDEV
            && (try? identity(reverseSource)) == reverseBefore
            && !fileManager.fileExists(atPath: reverseTarget)
        let facts: [String: Any] = [
            "forward_return_code": Int(forward),
            "forward_errno": Int(forwardError),
            "reverse_return_code": Int(reverse),
            "reverse_errno": Int(reverseError),
            "source_preserved": (try? identity(source)) == sourceBefore,
            "reverse_source_preserved": (try? identity(reverseSource)) == reverseBefore,
        ]
        return (
            passed,
            "跨卷重命名双向均返回 EXDEV；跨卷移动须由应用层复制、校验、删除完成",
            facts
        )
    }

    check("cross_volume_trash_uses_volume_trash", required: false) {
        let path = crossVolume + "/volume-trash-\(token).md"
        try writeFile(path, "volume\n")
        let before = try identity(path)
        var resulting: NSURL?
        try fileManager.trashItem(
            at: URL(fileURLWithPath: path),
            resultingItemURL: &resulting
        )
        guard let url = resulting as URL? else {
            throw failure("回收站未返回结果 URL")
        }
        defer { try? fileManager.removeItem(at: url) }
        let after = try? identity(url.path)
        let bytes = try? contents(url.path)
        // /var 与 /private/var 是同一路径的两种写法；比较前统一解析符号链接。
        let mountPath = URL(fileURLWithPath: crossVolume).resolvingSymlinksInPath().path
        let onMountPoint = url.resolvingSymlinksInPath().path.hasPrefix(mountPath)
        let passed = !fileManager.fileExists(atPath: path)
            && after == before
            && bytes == Data("volume\n".utf8)
            && onMountPoint
        let facts: [String: Any] = [
            "resulting_url": url.path,
            "on_mount_point": onMountPoint,
            "identity_preserved": after == before,
            "bytes_preserved": bytes == Data("volume\n".utf8),
        ]
        return (passed, "跨卷回收站行为记录（信息项）", facts)
    }
}

let report: [String: Any] = [
    "probe": "m5-file-capabilities",
    "platform": "macos",
    "root": root,
    "trash_root": trashRoot,
    "cross_volume": crossVolume ?? NSNull(),
    "case_insensitive": caseInsensitive,
    "checks": checks,
]

do {
    let data = try JSONSerialization.data(
        withJSONObject: report,
        options: [.prettyPrinted, .sortedKeys]
    )
    FileHandle.standardOutput.write(data)
    FileHandle.standardOutput.write(Data("\n".utf8))
} catch {
    FileHandle.standardError.write(Data("JSON 输出失败: \(error)\n".utf8))
    exit(2)
}

let requiredFailed = checks.contains { entry in
    (entry["required"] as? Bool ?? true) && (entry["status"] as? String) != "pass"
}
exit(requiredFailed ? 1 : 0)
