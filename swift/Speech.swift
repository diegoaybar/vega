// Bridge to Apple's on-device speech recognition (SpeechAnalyzer +
// SpeechTranscriber, macOS 26).
//
// Like Translate.swift this exposes a small C ABI that Rust calls (see
// src/speech.rs). Rust decodes the audio (16 kHz mono s16) and pushes it in
// with `vega_speech_feed`; results come back through a callback as lines of
// "start\tend\ttext" (seconds from the start of the session), one line per
// word-level run, so Rust can cut them into subtitle cues. Nothing leaves
// the Mac.

import AVFoundation
import CoreMedia
import Foundation
import Speech

public typealias VegaSpeechCallback = @convention(c) (UInt64, Int32, UnsafePointer<CChar>?) -> Void

private let SPEECH_READY: Int32 = 0  // text: resolved locale identifier
private let SPEECH_PROGRESS: Int32 = 1  // text: download fraction, "0.42"
private let SPEECH_UNSUPPORTED: Int32 = 2  // text: requested locale
private let SPEECH_UNAVAILABLE: Int32 = 3
private let SPEECH_ERROR: Int32 = 4  // text: description
private let SPEECH_RESULT: Int32 = 5  // text: "start\tend\ttext" lines
private let SPEECH_FINISHED: Int32 = 6

private let INPUT_RATE: Double = 16_000

private func send(_ callback: VegaSpeechCallback, _ id: UInt64, _ status: Int32, _ text: String) {
    text.withCString { callback(id, status, $0) }
}

/// 1 when this Mac can transcribe on-device.
@_cdecl("vega_speech_available")
public func vegaSpeechAvailable() -> Int32 {
    if #available(macOS 26.0, *) {
        return SpeechTranscriber.isAvailable ? 1 : 0
    }
    return 0
}

/// Picks a supported locale for a language code that may lack a region:
/// the exact code, then the language in the user's region, then its most
/// likely region ("en" → en-US, "pt" → pt-BR, "zh-Hant" → zh-TW).
/// SpeechTranscriber.supportedLocale(equivalentTo:) alone may pick any
/// region (it maps "en" to en-ZA).
@available(macOS 26.0, *)
private func resolveLocale(_ code: String) async -> Locale? {
    let supported = await SpeechTranscriber.supportedLocales
    func find(_ tag: String) -> Locale? {
        supported.first { $0.identifier(.bcp47).caseInsensitiveCompare(tag) == .orderedSame }
    }
    let language = Locale.Language(identifier: code)
    let base = language.languageCode?.identifier ?? code
    var candidates = [code.replacingOccurrences(of: "_", with: "-")]
    if let region = Locale.current.region?.identifier {
        candidates.append("\(base)-\(region)")
    }
    if let region = language.maximalIdentifier.split(separator: "-").last {
        candidates.append("\(base)-\(region)")
    }
    for tag in candidates {
        if let match = find(tag) { return match }
    }
    if let match = supported.first(where: { $0.language.languageCode?.identifier == base }) {
        return match
    }
    return await SpeechTranscriber.supportedLocale(equivalentTo: Locale(identifier: code))
}

/// Makes sure the speech model for `code` is installed, downloading it if
/// needed. Calls back with SPEECH_PROGRESS while downloading, then exactly one
/// of SPEECH_READY (text: the locale to pass to `vega_speech_start`),
/// SPEECH_UNSUPPORTED, SPEECH_UNAVAILABLE or SPEECH_ERROR.
@_cdecl("vega_speech_prepare")
public func vegaSpeechPrepare(_ id: UInt64, _ code: UnsafePointer<CChar>, _ callback: VegaSpeechCallback) {
    let code = String(cString: code)
    guard #available(macOS 26.0, *), SpeechTranscriber.isAvailable else {
        send(callback, id, SPEECH_UNAVAILABLE, "")
        return
    }
    Task.detached(priority: .utility) {
        guard let locale = await resolveLocale(code) else {
            send(callback, id, SPEECH_UNSUPPORTED, code)
            return
        }
        let transcriber = SpeechTranscriber(locale: locale, preset: .transcription)
        do {
            if await !AssetInventory.reservedLocales.contains(where: { $0.identifier == locale.identifier }) {
                _ = try? await AssetInventory.reserve(locale: locale)
            }
            if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
                let progress = request.progress
                let reporter = Task.detached {
                    while !Task.isCancelled {
                        send(callback, id, SPEECH_PROGRESS, String(format: "%.3f", progress.fractionCompleted))
                        try? await Task.sleep(nanoseconds: 500_000_000)
                    }
                }
                defer { reporter.cancel() }
                try await request.downloadAndInstall()
            }
            send(callback, id, SPEECH_READY, locale.identifier)
        } catch {
            send(callback, id, SPEECH_ERROR, error.localizedDescription)
        }
    }
}

@available(macOS 26.0, *)
private final class Session: @unchecked Sendable {
    let id: UInt64
    let callback: VegaSpeechCallback
    let raw: AsyncStream<[Int16]>
    let rawInput: AsyncStream<[Int16]>.Continuation
    var task: Task<Void, Never>?
    let lock = NSLock()
    var analyzer: SpeechAnalyzer?
    var cancelled = false

    init(id: UInt64, callback: VegaSpeechCallback) {
        self.id = id
        self.callback = callback
        (raw, rawInput) = AsyncStream.makeStream(of: [Int16].self)
    }

    func run(locale: Locale) async {
        let transcriber = SpeechTranscriber(
            locale: locale,
            transcriptionOptions: [],
            reportingOptions: [],
            attributeOptions: [.audioTimeRange]
        )
        let analyzer = SpeechAnalyzer(
            modules: [transcriber],
            options: .init(priority: .utility, modelRetention: .lingering)
        )
        lock.withLock { self.analyzer = analyzer }
        guard
            let inputFormat = AVAudioFormat(
                commonFormat: .pcmFormatInt16, sampleRate: INPUT_RATE, channels: 1, interleaved: true),
            let format = await SpeechAnalyzer.bestAvailableAudioFormat(
                compatibleWith: [transcriber], considering: inputFormat)
        else {
            send(callback, id, SPEECH_ERROR, "no compatible audio format")
            return
        }
        let converter = format == inputFormat ? nil : AVAudioConverter(from: inputFormat, to: format)
        let (input, builder) = AsyncStream.makeStream(of: AnalyzerInput.self)
        let id = self.id
        let callback = self.callback
        let results = Task {
            do {
                for try await result in transcriber.results where result.isFinal {
                    let lines = Session.runs(result.text)
                    if !lines.isEmpty {
                        send(callback, id, SPEECH_RESULT, lines)
                    }
                }
            } catch {
                send(callback, id, SPEECH_ERROR, error.localizedDescription)
            }
        }
        do {
            try await analyzer.start(inputSequence: input)
            for await samples in raw {
                guard let buffer = Session.buffer(samples, inputFormat, converter, format) else { continue }
                builder.yield(AnalyzerInput(buffer: buffer))
            }
            builder.finish()
            if lock.withLock({ cancelled }) {
                await analyzer.cancelAndFinishNow()
            } else {
                try await analyzer.finalizeAndFinishThroughEndOfInput()
            }
        } catch {
            builder.finish()
            await analyzer.cancelAndFinishNow()
            send(callback, id, SPEECH_ERROR, error.localizedDescription)
        }
        _ = await results.value
        send(callback, id, SPEECH_FINISHED, "")
    }

    /// One "start\tend\ttext" line per run that carries a time range.
    static func runs(_ text: AttributedString) -> String {
        var out = ""
        for run in text.runs {
            guard let range = run.audioTimeRange else { continue }
            let piece = String(text[run.range].characters)
                .replacingOccurrences(of: "\t", with: " ")
                .replacingOccurrences(of: "\n", with: " ")
            if piece.isEmpty { continue }
            let start = range.start.seconds
            let end = range.end.seconds
            guard start.isFinite, end.isFinite else { continue }
            out += String(format: "%.3f\t%.3f\t", start, end) + piece + "\n"
        }
        return out
    }

    static func buffer(
        _ samples: [Int16], _ inputFormat: AVAudioFormat, _ converter: AVAudioConverter?, _ format: AVAudioFormat
    ) -> AVAudioPCMBuffer? {
        let count = AVAudioFrameCount(samples.count)
        guard count > 0, let source = AVAudioPCMBuffer(pcmFormat: inputFormat, frameCapacity: count) else {
            return nil
        }
        source.frameLength = count
        samples.withUnsafeBufferPointer { src in
            source.int16ChannelData![0].update(from: src.baseAddress!, count: samples.count)
        }
        guard let converter else { return source }
        let ratio = format.sampleRate / inputFormat.sampleRate
        let capacity = AVAudioFrameCount((Double(count) * ratio).rounded(.up)) + 32
        guard let out = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return nil }
        var consumed = false
        var error: NSError?
        converter.convert(to: out, error: &error) { _, status in
            if consumed {
                status.pointee = .noDataNow
                return nil
            }
            consumed = true
            status.pointee = .haveData
            return source
        }
        return error == nil && out.frameLength > 0 ? out : nil
    }
}

private let sessionsLock = NSLock()
nonisolated(unsafe) private var sessions: [UInt64: AnyObject] = [:]

/// Starts transcribing with the locale `vega_speech_prepare` resolved.
/// Results arrive through `callback`; SPEECH_FINISHED is always the last call.
@_cdecl("vega_speech_start")
public func vegaSpeechStart(_ id: UInt64, _ locale: UnsafePointer<CChar>, _ callback: VegaSpeechCallback) {
    let locale = Locale(identifier: String(cString: locale))
    guard #available(macOS 26.0, *) else {
        send(callback, id, SPEECH_UNAVAILABLE, "")
        send(callback, id, SPEECH_FINISHED, "")
        return
    }
    let session = Session(id: id, callback: callback)
    sessionsLock.withLock { sessions[id] = session }
    session.task = Task.detached(priority: .utility) {
        await session.run(locale: locale)
        sessionsLock.withLock { _ = sessions.removeValue(forKey: id) }
    }
}

/// Appends `count` 16 kHz mono samples to the session.
@_cdecl("vega_speech_feed")
public func vegaSpeechFeed(_ id: UInt64, _ samples: UnsafePointer<Int16>, _ count: Int) {
    guard #available(macOS 26.0, *) else { return }
    guard let session = sessionsLock.withLock({ sessions[id] }) as? Session else { return }
    session.rawInput.yield(Array(UnsafeBufferPointer(start: samples, count: count)))
}

/// Ends the input: what was fed is transcribed to the end, then FINISHED.
@_cdecl("vega_speech_finish")
public func vegaSpeechFinish(_ id: UInt64) {
    guard #available(macOS 26.0, *) else { return }
    guard let session = sessionsLock.withLock({ sessions[id] }) as? Session else { return }
    session.rawInput.finish()
}

/// Stops at once, dropping audio not yet transcribed; FINISHED still follows.
@_cdecl("vega_speech_cancel")
public func vegaSpeechCancel(_ id: UInt64) {
    guard #available(macOS 26.0, *) else { return }
    guard let session = sessionsLock.withLock({ sessions[id] }) as? Session else { return }
    session.lock.withLock { session.cancelled = true }
    session.rawInput.finish()
    let analyzer = session.lock.withLock { session.analyzer }
    if let analyzer {
        Task.detached { await analyzer.cancelAndFinishNow() }
    }
}
