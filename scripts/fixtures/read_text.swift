// 用法：read_text <image.png> [language ...]
// 用系统 Vision 读取图片文字，输出识别行与每行中心的归一化截图坐标。
// 只读取传入图片，不访问其它文件；语言缺省为 zh-Hans 与 en-US。
import Foundation
import ImageIO
import Vision

let args = CommandLine.arguments
guard args.count >= 2 else {
    FileHandle.standardError.write("usage: read_text <image> [language ...]\n".data(using: .utf8)!)
    exit(2)
}
let url = URL(fileURLWithPath: args[1])
guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
    FileHandle.standardError.write("cannot load image\n".data(using: .utf8)!)
    exit(3)
}
let languages = Array(args.dropFirst(2))
let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
request.usesLanguageCorrection = false
if !languages.isEmpty {
    request.recognitionLanguages = languages
}
let handler = VNImageRequestHandler(cgImage: image, options: [:])
do {
    try handler.perform([request])
} catch {
    FileHandle.standardError.write("vision failed: \(error)\n".data(using: .utf8)!)
    exit(4)
}
let regions = (request.results ?? []).compactMap { item -> [String: Any]? in
    guard let text = item.topCandidates(1).first?.string else { return nil }
    return ["text": text, "x": item.boundingBox.midX, "y": 1 - item.boundingBox.midY]
}
let payload: [String: Any] = ["lines": regions.compactMap { $0["text"] }, "regions": regions]
let data = try JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])
FileHandle.standardOutput.write(data)
