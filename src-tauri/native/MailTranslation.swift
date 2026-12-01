// The Rust caller supplies UTF-8 buffers in memory. This bridge never starts a
// process, logs mail or sends its text to a translation service.
import Foundation
import Translation

public typealias WriteTranslation = @convention(c) (UnsafeMutableRawPointer?, UnsafePointer<UInt8>?, Int) -> Void

// Codes: 0 success, 1 OS unsupported, 2 languages not installed, 3 language
// pair unsupported, 4 translation failed, 5 timed out.
@available(macOS 26.0, *)
private final class Outcome: @unchecked Sendable {
    var code: Int32 = 4
    var text: String = ""
    // Set by the task before signaling; only read after a successful wait.
    let finished = DispatchSemaphore(value: 0)
}

@available(macOS 26.0, *)
private func translate(_ text: String, into result: Outcome) async {
    defer { result.finished.signal() }
    let source = Locale.Language(identifier: "en")
    let target = Locale.Language(identifier: "zh-Hans")
    let session: TranslationSession
    switch await LanguageAvailability().status(from: source, to: target) {
    case .installed: session = TranslationSession(installedSource: source, target: target)
    case .supported: result.code = 2; return
    case .unsupported: result.code = 3; return
    @unknown default: return
    }
    do {
        var output: [String] = []
        // Apple accepts a line of text per request. Bound long lines too:
        // never silently cut off a paragraph, link or the end of the email.
        for line in text.components(separatedBy: "\n") {
            if line.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                output.append(line); continue
            }
            var rest = line[...]
            var parts: [String] = []
            while !rest.isEmpty {
                try Task.checkCancellation()
                var end = rest.index(rest.startIndex, offsetBy: 1600, limitedBy: rest.endIndex) ?? rest.endIndex
                if end < rest.endIndex, let space = rest[..<end].lastIndex(where: { $0.isWhitespace }) {
                    end = rest.index(after: space)
                }
                let piece = String(rest[..<end])
                if piece.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    parts.append(piece)
                } else {
                    let translated = try await session.translate(piece).targetText
                    guard !translated.isEmpty else { return }
                    parts.append(translated)
                }
                rest = rest[end...]
            }
            output.append(parts.joined(separator: " "))
        }
        result.text = output.joined(separator: "\n")
        result.code = 0
    } catch TranslationError.notInstalled {
        result.code = 2
    } catch {
        // Framework errors may include details about a request: don't expose
        // their original descriptions to logs or to the WebView.
        result.code = 4
    }
}

// Synchronous only on the Rust blocking pool, never on the AppKit UI thread.
@_cdecl("freemail_translate_installed")
public func translateInstalled(_ bytes: UnsafePointer<UInt8>, _ count: Int, _ sink: UnsafeMutableRawPointer?, _ write: WriteTranslation) -> Int32 {
    guard #available(macOS 26.0, *) else { return 1 }
    let text = String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
    let result = Outcome()
    let job = Task.detached { await translate(text, into: result) }
    // No pointer passed in by Rust is ever captured by the asynchronous work.
    guard result.finished.wait(timeout: .now() + 120) == .success else { job.cancel(); return 5 }
    if result.code == 0 {
        Array(result.text.utf8).withUnsafeBufferPointer { buffer in write(sink, buffer.baseAddress, buffer.count) }
    }
    return result.code
}
