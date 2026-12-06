// M5 任务 7.3 LaunchServices 探针。
//
// 查询文件与内容类型的默认应用、打开候选以及应用的实际前台窗口顺序。
// 另外可为临时夹具生成 Finder 替身，并回读替身指向的文件。
// 由 scripts/drive_m5_association.py 编译并调用，stdout 只输出 JSON。

import AppKit
import ApplicationServices
import Foundation
import CoreServices
import UniformTypeIdentifiers

func retainedURL(_ raw: Unmanaged<CFURL>?) -> URL? {
    guard let raw else {
        return nil
    }
    return raw.takeRetainedValue() as URL
}

func bundleIdentifier(_ url: URL) -> String? {
    Bundle(url: url)?.bundleIdentifier
}

let arguments = CommandLine.arguments

func argumentValue(_ name: String) -> String? {
    guard let index = arguments.firstIndex(of: name),
          index + 1 < arguments.count else {
        return nil
    }
    return arguments[index + 1]
}

if let value = argumentValue("--window-order"), let pid = pid_t(value), pid > 0 {
    let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID)
        as? [[String: Any]] ?? []
    let order = windows.compactMap { window -> Int? in
        guard window[kCGWindowOwnerPID as String] as? Int == Int(pid),
              window[kCGWindowLayer as String] as? Int == 0 else {
            return nil
        }
        return window[kCGWindowNumber as String] as? Int
    }
    let payload: [String: Any] = [
        "front_pid": NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0,
        "front_to_back": order,
    ]
    FileHandle.standardOutput.write(try JSONSerialization.data(withJSONObject: payload))
    exit(0)
}

if let aliasPath = argumentValue("--alias"), let targetPath = argumentValue("--target") {
    let alias = URL(fileURLWithPath: aliasPath)
    let target = URL(fileURLWithPath: targetPath)
    let bookmark = try target.bookmarkData(options: .suitableForBookmarkFile)
    try URL.writeBookmarkData(bookmark, to: alias)
    let resolved = try URL(resolvingAliasFileAt: alias, options: [.withoutUI])
    let payload = ["resolved_target": resolved.path]
    FileHandle.standardOutput.write(try JSONSerialization.data(withJSONObject: payload))
    exit(0)
}

guard let rawPath = argumentValue("--path") else {
    FileHandle.standardError.write(Data("缺少 --path 参数\n".utf8))
    exit(2)
}

let url = URL(fileURLWithPath: rawPath)
let uti = UTType(filenameExtension: url.pathExtension)?.identifier

var defaultURL = retainedURL(
    LSCopyDefaultApplicationURLForURL(url as CFURL, .all, nil))
var contentDefault: URL? = nil
if let uti {
    contentDefault = retainedURL(
        LSCopyDefaultApplicationURLForContentType(uti as CFString, .all, nil))
}
if defaultURL == nil {
    defaultURL = contentDefault
}

var candidates: [[String: String]] = []
if let rawCandidates = LSCopyApplicationURLsForURL(url as CFURL, .all) {
    let list = rawCandidates.takeRetainedValue() as NSArray
    for case let item as URL in list {
        candidates.append([
            "path": item.path,
            "bundle_id": bundleIdentifier(item) ?? "",
        ])
    }
}

let payload: [String: Any] = [
    "path": url.path,
    "uti": uti ?? "",
    "default_url": defaultURL?.path ?? "",
    "default_bundle_id": defaultURL.flatMap(bundleIdentifier) ?? "",
    "content_type_default_url": contentDefault?.path ?? "",
    "content_type_default_bundle_id": contentDefault.flatMap(bundleIdentifier) ?? "",
    "candidates": candidates,
]
let data = try JSONSerialization.data(withJSONObject: payload, options: [])
FileHandle.standardOutput.write(data)
