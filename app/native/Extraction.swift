import AppKit
import Foundation
import ImageIO
import PDFKit
import Vision
import WebKit

// An isolated system-framework worker. It never writes beside the source file.
// Usage: stology-extract [--text-only] <source path> <dedicated cache directory>
//        stology-extract --pages <PDF>
//        stology-extract --slides <PPT or PPTX> <dedicated work directory> <output PDF>
// stdout is one JSON object; all failures go to stderr with a nonzero exit code.
struct ExtractionFailure: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

let maximumInputBytes: UInt64 = 100 * 1024 * 1024
let maximumOutputBytes = 128 * 1024 * 1024
let maximumPixels = 100_000_000
let maximumDimension = 1600

func recognize(_ image: CGImage) throws -> String {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = true
    let supported = try request.supportedRecognitionLanguages()
    let languages = ["ko-KR", "en-US"].filter { supported.contains($0) }
    if !languages.isEmpty { request.recognitionLanguages = languages }
    do {
        try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
    } catch {
        throw ExtractionFailure("시스템 OCR 실패: \(error.localizedDescription)")
    }
    // Vision returns observations in reading order. Coordinates refer to the
    // raster supplied to the model, so text and the visual input stay aligned.
    return (request.results ?? []).compactMap { $0.topCandidates(1).first?.string }
        .joined(separator: "\n")
}

func encodeImage(
    _ image: CGImage,
    typeIdentifier: CFString,
    properties: CFDictionary?,
    formatName: String,
    at url: URL,
    reserveBytes: (Int) throws -> Void
) throws {
    let data = NSMutableData()
    guard let destination = CGImageDestinationCreateWithData(data, typeIdentifier, 1, nil) else {
        throw ExtractionFailure("시스템 \(formatName) 인코더를 시작할 수 없습니다.")
    }
    CGImageDestinationAddImage(destination, image, properties)
    guard CGImageDestinationFinalize(destination) else {
        throw ExtractionFailure("미리보기 \(formatName)를 만들 수 없습니다.")
    }
    try reserveBytes(data.length)
    // The caller owns this private, content-addressed cache. Atomic replacement
    // permits a retry after a partial extraction without exposing partial files.
    do { try (data as Data).write(to: url, options: [.atomic]) }
    catch { throw ExtractionFailure("추출 이미지 저장 실패: \(error.localizedDescription)") }
}

func encodePNG(_ image: CGImage, at url: URL, reserveBytes: (Int) throws -> Void) throws {
    try encodeImage(
        image,
        typeIdentifier: "public.png" as CFString,
        properties: nil,
        formatName: "PNG",
        at: url,
        reserveBytes: reserveBytes
    )
}

func encodeJPEG(_ image: CGImage, at url: URL, reserveBytes: (Int) throws -> Void) throws {
    let options: [CFString: Any] = [kCGImageDestinationLossyCompressionQuality: 0.85]
    try encodeImage(
        image,
        typeIdentifier: "public.jpeg" as CFString,
        properties: options as CFDictionary,
        formatName: "JPEG",
        at: url,
        reserveBytes: reserveBytes
    )
}

final class VisualScanState {
    var isVisual = false
    var streamStack: [CGPDFContentStreamRef] = []
    let table: CGPDFOperatorTableRef
    let fallbackResources: CGPDFDictionaryRef
    init(table: CGPDFOperatorTableRef, fallbackResources: CGPDFDictionaryRef) {
        self.table = table
        self.fallbackResources = fallbackResources
    }
}

private let visualMarkCallback: CGPDFOperatorCallback = { scanner, info in
    guard let info = info else { return }
    let state = Unmanaged<VisualScanState>.fromOpaque(info).takeUnretainedValue()
    state.isVisual = true
    CGPDFScannerStop(scanner)
}

private let doOperatorCallback: CGPDFOperatorCallback = { scanner, info in
    guard let info = info else { return }
    let state = Unmanaged<VisualScanState>.fromOpaque(info).takeUnretainedValue()
    if state.isVisual {
        CGPDFScannerStop(scanner)
        return
    }
    var namePtr: UnsafePointer<CChar>? = nil
    guard CGPDFScannerPopName(scanner, &namePtr),
          let namePtr,
          let currentStream = state.streamStack.last,
          let obj = CGPDFContentStreamGetResource(currentStream, "XObject", namePtr) else {
        state.isVisual = true
        CGPDFScannerStop(scanner)
        return
    }
    var xobjStream: CGPDFStreamRef? = nil
    guard CGPDFObjectGetValue(obj, .stream, &xobjStream),
          let xobjStream,
          let dict = CGPDFStreamGetDictionary(xobjStream) else {
        state.isVisual = true
        CGPDFScannerStop(scanner)
        return
    }
    var subtypePtr: UnsafePointer<CChar>? = nil
    if CGPDFDictionaryGetName(dict, "Subtype", &subtypePtr),
       let subtypePtr,
       String(cString: subtypePtr) == "Form" {
        if state.streamStack.count >= 8 {
            state.isVisual = true
            CGPDFScannerStop(scanner)
            return
        }
        var resDict: CGPDFDictionaryRef? = nil
        let resources = CGPDFDictionaryGetDictionary(dict, "Resources", &resDict) ? (resDict ?? state.fallbackResources) : state.fallbackResources
        let childStream = CGPDFContentStreamCreateWithStream(xobjStream, resources, currentStream)
        state.streamStack.append(childStream)
        let childScanner = CGPDFScannerCreate(childStream, state.table, info)
        CGPDFScannerScan(childScanner)
        state.streamStack.removeLast()
        if state.isVisual {
            CGPDFScannerStop(scanner)
        }
    } else {
        state.isVisual = true
        CGPDFScannerStop(scanner)
    }
}

func hasVisualContent(_ page: PDFPage) -> Bool {
    for annotation in page.annotations {
        let kind = annotation.type ?? ""
        if !["Link", "FreeText", "Text"].contains(kind) {
            return true
        }
    }
    guard let pageRef = page.pageRef else { return true }
    guard let table = CGPDFOperatorTableCreate() else { return true }
    for op in ["BI", "S", "s", "f", "F", "f*", "B", "B*", "b", "b*", "sh"] {
        CGPDFOperatorTableSetCallback(table, op, visualMarkCallback)
    }
    CGPDFOperatorTableSetCallback(table, "Do", doOperatorCallback)

    guard let pageDict = pageRef.dictionary else { return true }
    var pageRes: CGPDFDictionaryRef? = nil
    let fallbackResources = (CGPDFDictionaryGetDictionary(pageDict, "Resources", &pageRes) ? pageRes : nil) ?? pageDict
    let state = VisualScanState(table: table, fallbackResources: fallbackResources)
    let stream = CGPDFContentStreamCreateWithPage(pageRef)
    state.streamStack.append(stream)
    let info = Unmanaged.passUnretained(state).toOpaque()
    let scanner = CGPDFScannerCreate(stream, table, info)
    withExtendedLifetime(state) {
        _ = CGPDFScannerScan(scanner)
    }
    return state.isVisual
}

func raster(_ page: PDFPage) throws -> CGImage {
    guard let pageRef = page.pageRef else { throw ExtractionFailure("PDF 페이지를 읽을 수 없습니다.") }
    let bounds = pageRef.getBoxRect(.mediaBox)
    guard bounds.width.isFinite, bounds.height.isFinite, bounds.width > 0, bounds.height > 0,
          bounds.width < 1_000_000, bounds.height < 1_000_000 else {
        throw ExtractionFailure("PDF 페이지의 크기가 올바르지 않습니다.")
    }
    let rotated = abs(pageRef.rotationAngle) % 180 != 0
    let originalWidth = rotated ? bounds.height : bounds.width
    let originalHeight = rotated ? bounds.width : bounds.height
    let scale = min(CGFloat(maximumDimension) / max(originalWidth, originalHeight), 2)
    let width = max(1, Int(ceil(originalWidth * scale)))
    let height = max(1, Int(ceil(originalHeight * scale)))
    guard let context = CGContext(data: nil, width: width, height: height,
                                  bitsPerComponent: 8, bytesPerRow: width * 4,
                                  space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else {
        throw ExtractionFailure("PDF 이미지 메모리를 할당할 수 없습니다.")
    }
    let rect = CGRect(x: 0, y: 0, width: width, height: height)
    context.setFillColor(CGColor(gray: 1, alpha: 1))
    context.fill(rect)
    // PDFKit draws the editable annotations as well as page contents. Its draw
    // method already applies box origin and page rotation; applying the CGPDF
    // drawing transform here would rotate/translate the page a second time.
    context.scaleBy(x: CGFloat(width) / originalWidth, y: CGFloat(height) / originalHeight)
    page.displaysAnnotations = true
    page.draw(with: .mediaBox, to: context)
    guard let image = context.makeImage() else { throw ExtractionFailure("PDF 페이지 이미지를 만들 수 없습니다.") }
    return image
}

func decodeImage(_ url: URL) throws -> CGImage {
    guard let source = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary),
          CGImageSourceGetCount(source) > 0,
          let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
          let width = properties[kCGImagePropertyPixelWidth] as? Int,
          let height = properties[kCGImagePropertyPixelHeight] as? Int else {
        throw ExtractionFailure("손상되었거나 시스템이 디코딩할 수 없는 이미지입니다.")
    }
    guard width > 0, height > 0, width <= maximumPixels / height else {
        throw ExtractionFailure("이미지가 1억 픽셀 제한을 초과하거나 크기가 올바르지 않습니다.")
    }
    let options: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: maximumDimension,
        kCGImageSourceShouldCacheImmediately: true
    ]
    guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
        throw ExtractionFailure("이미지 픽셀을 디코딩하지 못했습니다. 파일이 손상되었을 수 있습니다.")
    }
    return image
}

func extractPDFPage(
    _ page: PDFPage,
    index: Int,
    output: URL,
    textOnly: Bool,
    reserveBytes: (Int) throws -> Void
) throws -> [String: Any] {
    var text = (page.string ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    let nonWhitespaceCount = text.filter { !$0.isWhitespace }.count
    let needsOCR = nonWhitespaceCount < 32
    let needsImage = !textOnly && (needsOCR || hasVisualContent(page))
    var rasterized: CGImage? = nil
    if needsOCR || needsImage {
        let image = try raster(page)
        if needsOCR {
            let ocr = try recognize(image)
            if text.isEmpty { text = ocr }
            else {
                let additional = ocr.components(separatedBy: .newlines).filter { !text.contains($0) && !$0.isEmpty }
                if !additional.isEmpty { text += "\n" + additional.joined(separator: "\n") }
            }
        }
        if needsImage {
            rasterized = image
        }
    }
    // PDFPage.string covers page text, not editable note contents.
    // Retain visible text notes even on pages where body text is
    // plentiful and OCR is intentionally skipped. Ink/highlight
    // appearance is represented in the accompanying page image.
    let notes = page.annotations.filter {
        $0.shouldDisplay && ["FreeText", "Text"].contains($0.type ?? "")
    }.compactMap { $0.contents?.trimmingCharacters(in: .whitespacesAndNewlines) }
     .filter { !$0.isEmpty }
    if !notes.isEmpty {
        text += (text.isEmpty ? "" : "\n\n") + "[PDF 메모]\n" + notes.joined(separator: "\n")
    }
    var images: [[String: Any]] = []
    if let image = rasterized {
        let imageURL = output.appendingPathComponent(String(format: "page-%04d.jpg", index + 1))
        try encodeJPEG(image, at: imageURL, reserveBytes: reserveBytes)
        images.append(["path": imageURL.path, "mime": "image/jpeg"])
    }
    return ["locator": ["kind": "page", "index": index + 1], "text": text, "images": images]
}

func extract(source: URL, output: URL, textOnly: Bool) throws -> [String: Any] {
    let manager = FileManager.default
    let info = try source.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
    guard info.isRegularFile == true else { throw ExtractionFailure("입력은 일반 파일이어야 합니다.") }
    guard let size = info.fileSize, size > 0, UInt64(size) <= maximumInputBytes else {
        throw ExtractionFailure("빈 파일이거나 100 MiB 입력 제한을 초과했습니다.")
    }
    try manager.createDirectory(at: output, withIntermediateDirectories: true)
    let outputInfo = try output.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
    guard outputInfo.isDirectory == true, outputInfo.isSymbolicLink != true else {
        throw ExtractionFailure("캐시는 심볼릭 링크가 아닌 전용 폴더여야 합니다.")
    }
    let stateLock = NSLock()
    var totalBytes = 0
    let reserveBytes: (Int) throws -> Void = { count in
        stateLock.lock()
        defer { stateLock.unlock() }
        guard totalBytes <= maximumOutputBytes - count else {
            throw ExtractionFailure("추출 이미지 캐시가 128 MiB 제한을 초과합니다. 자료를 나누어 추가하세요.")
        }
        totalBytes += count
    }
    let ext = source.pathExtension.lowercased()
    if ext == "pdf" {
        let pageCount: Int
        do {
            guard let probe = PDFDocument(url: source) else { throw ExtractionFailure("손상되었거나 읽을 수 없는 PDF입니다.") }
            guard !probe.isEncrypted, !probe.isLocked else {
                throw ExtractionFailure("암호화된 PDF는 지원하지 않습니다. 암호화하지 않은 사본을 추가하세요.")
            }
            guard probe.pageCount > 0, probe.pageCount <= 100 else {
                throw ExtractionFailure("PDF 페이지 수는 1~100이어야 합니다. 자료를 나누어 추가하세요.")
            }
            pageCount = probe.pageCount
        }
        var results = [Result<[String: Any], Error>?](repeating: nil, count: pageCount)
        let workerCount = min(pageCount, max(1, ProcessInfo.processInfo.activeProcessorCount))
        var nextIndex = 0
        var earlyFailure = false
        var workerOpenFailure: Error? = nil
        DispatchQueue.concurrentPerform(iterations: workerCount) { _ in
            guard let workerDoc = PDFDocument(url: source) else {
                stateLock.lock()
                earlyFailure = true
                if workerOpenFailure == nil {
                    workerOpenFailure = ExtractionFailure("손상되었거나 읽을 수 없는 PDF입니다.")
                }
                stateLock.unlock()
                return
            }
            while true {
                stateLock.lock()
                if earlyFailure || nextIndex >= pageCount {
                    stateLock.unlock()
                    return
                }
                let index = nextIndex
                nextIndex += 1
                stateLock.unlock()

                let outcome: Result<[String: Any], Error> = autoreleasepool {
                    do {
                        guard let page = workerDoc.page(at: index) else {
                            throw ExtractionFailure("PDF \(index + 1)페이지를 읽을 수 없습니다.")
                        }
                        let unit = try extractPDFPage(
                            page,
                            index: index,
                            output: output,
                            textOnly: textOnly,
                            reserveBytes: reserveBytes
                        )
                        return .success(unit)
                    } catch {
                        return .failure(error)
                    }
                }
                stateLock.lock()
                results[index] = outcome
                if case .failure = outcome {
                    earlyFailure = true
                }
                stateLock.unlock()
            }
        }
        var units: [[String: Any]] = []
        units.reserveCapacity(pageCount)
        for index in 0..<pageCount {
            switch results[index] {
            case .success(let unit):
                units.append(unit)
            case .failure(let error):
                throw error
            case nil:
                if let workerOpenFailure {
                    throw workerOpenFailure
                }
                throw ExtractionFailure("PDF \(index + 1)페이지를 읽을 수 없습니다.")
            }
        }
        return ["kind": "pdf", "units": units]
    }
    guard ["png", "jpg", "jpeg", "heic", "heif"].contains(ext) else {
        throw ExtractionFailure("이 추출기는 PDF, PNG, JPEG, HEIC만 지원합니다.")
    }
    let image = try decodeImage(source)
    let text = try recognize(image)
    var images: [[String: Any]] = []
    if !textOnly {
        let imageURL = output.appendingPathComponent("image-0001.png")
        try encodePNG(image, at: imageURL, reserveBytes: reserveBytes)
        images.append(["path": imageURL.path, "mime": "image/png"])
    }
    let units: [[String: Any]] = [["locator": ["kind": "image", "index": 1], "text": text, "images": images]]
    return ["kind": "image", "units": units]
}

/// Turns a presentation into a PDF with one page per slide. Quick Look lays the
/// slides out as HTML; its own viewer shows them one at a time in another
/// process, so the app displays this PDF in its scrolling PDF view instead.
final class SlideRenderer: NSObject, WKNavigationDelegate {
    private let web: WKWebView
    private let output: URL
    private var failure: Error?
    private var finished = false

    private init(output: URL) {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        // Document content never runs scripts; only the geometry query below does.
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        web = WKWebView(frame: NSRect(x: 0, y: 0, width: 1024, height: 768), configuration: configuration)
        self.output = output
        super.init()
        web.navigationDelegate = self
    }

    static func render(source: URL, work: URL, output: URL) throws {
        // Plain posix_spawn keeps qlmanage in this process group, so cancelling
        // the conversion stops both. Foundation's Process may start a new group.
        var arguments = ["/usr/bin/qlmanage", "-o", work.path, "-p", source.path].map { strdup($0) } + [nil]
        defer { arguments.forEach { free($0) } }
        var child: pid_t = 0
        guard posix_spawn(&child, "/usr/bin/qlmanage", nil, nil, &arguments, environ) == 0 else {
            throw ExtractionFailure("macOS 변환 도구를 실행하지 못했습니다.")
        }
        while waitpid(child, nil, 0) == -1 && errno == EINTR {}
        let folder = work.appendingPathComponent(source.lastPathComponent + ".qlpreview", isDirectory: true)
        let page = folder.appendingPathComponent("Preview.html")
        guard FileManager.default.fileExists(atPath: page.path) else {
            throw ExtractionFailure("macOS가 이 발표 자료를 변환하지 못했습니다.")
        }
        NSApplication.shared.setActivationPolicy(.prohibited)
        let renderer = SlideRenderer(output: output)
        // A slide can link remote pictures. Opening it must not contact anyone.
        let offline = #"""
        [{"trigger":{"url-filter":".*"},"action":{"type":"block"}},
         {"trigger":{"url-filter":"^file:"},"action":{"type":"ignore-previous-rules"}},
         {"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}}]
        """#
        guard let rules = WKContentRuleListStore(url: work) else {
            throw ExtractionFailure("발표 자료 변환을 준비할 수 없습니다.")
        }
        rules.compileContentRuleList(forIdentifier: "offline", encodedContentRuleList: offline) { list, error in
            guard let list else {
                renderer.finish(error ?? ExtractionFailure("발표 자료 변환을 준비할 수 없습니다."))
                return
            }
            renderer.web.configuration.userContentController.add(list)
            renderer.web.loadFileURL(page, allowingReadAccessTo: folder)
        }
        while !renderer.finished {
            RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.1))
        }
        if let failure = renderer.failure { throw failure }
    }

    private func finish(_ error: Error? = nil) {
        failure = error
        finished = true
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        Task { @MainActor in
            do {
                try await writePages()
                finish()
            } catch {
                finish(error)
            }
        }
    }
    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) { finish(error) }
    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) { finish(error) }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        finish(ExtractionFailure("발표 자료 변환이 중단되었습니다."))
    }

    @MainActor private func writePages() async throws {
        // Drop the gap and shadow Quick Look draws around each slide.
        let query = """
        const style = document.createElement('style');
        style.textContent = 'body{margin:0!important;background:#fff!important}'
            + 'div.slide{margin:0!important;box-shadow:none!important;-webkit-box-shadow:none!important}'
            + 'div.loading-slide{display:none!important}'
            + '*{font-synthesis-weight:none!important}';
        document.head.appendChild(style);
        // Fonts missing on this Mac (Calibri, Malgun Gothic) would fall back to a
        // Korean serif face without a bold. WebKit fakes that bold by drawing the
        // text four times, which repeats it when selected or extracted, so bold
        // Korean uses a face that has one. Quick Look also writes empty names.
        const named = element => {
            for (let e = element; e; e = e.parentElement) {
                const family = getComputedStyle(e).fontFamily.replace(/^(""|'')(, *)?/, '');
                if (family) return family;
            }
            return 'Arial';
        };
        const serif = /batang|바탕|myeongjo|myungjo|명조|gungsuh|궁서|times|georgia|garamond|cambria/i;
        const fonts = Array.from(document.body.querySelectorAll('*')).map(e => [e, named(e), getComputedStyle(e).fontWeight >= 600]);
        for (const [element, family, bold] of fonts) {
            element.style.fontFamily = family + (serif.test(family)
                ? ', "Times New Roman", ' + (bold ? '"Apple SD Gothic Neo", serif' : 'AppleMyungjo, serif') : ', Arial, "Apple SD Gothic Neo", sans-serif');
        }
        return Array.from(document.querySelectorAll('div.slide')).map(slide => {
            const r = slide.getBoundingClientRect();
            return [r.left + scrollX, r.top + scrollY, r.width, r.height];
        });
        """
        let value = try await web.callAsyncJavaScript(query, arguments: [:], contentWorld: .defaultClient)
        let slides = (value as? [[Double]] ?? []).filter { $0.count == 4 && $0[2] >= 1 && $0[3] >= 1 }
        guard !slides.isEmpty else { throw ExtractionFailure("표시할 슬라이드가 없습니다.") }
        let result = PDFDocument()
        for slide in slides {
            let configuration = WKPDFConfiguration()
            configuration.rect = CGRect(x: slide[0], y: slide[1], width: slide[2], height: slide[3])
            let data = try await web.pdf(configuration: configuration)
            guard let page = PDFDocument(data: data)?.page(at: 0) else {
                throw ExtractionFailure("슬라이드를 PDF로 만들지 못했습니다.")
            }
            result.insert(page, at: result.pageCount)
        }
        guard result.write(to: output) else { throw ExtractionFailure("변환 PDF를 저장하지 못했습니다.") }
    }
}

do {
    let args = CommandLine.arguments
    // `--pages <PDF>` only counts pages, so a run can be planned before extraction.
    if args.count == 3, args[1] == "--pages" {
        guard let document = PDFDocument(url: URL(fileURLWithPath: args[2])), !document.isLocked else {
            throw ExtractionFailure("PDF를 열 수 없습니다.")
        }
        print(document.pageCount)
        exit(0)
    }
    if args.count == 5, args[1] == "--slides" {
        try SlideRenderer.render(
            source: URL(fileURLWithPath: args[2]),
            work: URL(fileURLWithPath: args[3], isDirectory: true),
            output: URL(fileURLWithPath: args[4]))
        exit(0)
    }
    let textOnly: Bool
    let sourceArg: String
    let outputArg: String
    if args.count == 4, args[1] == "--text-only" {
        textOnly = true
        sourceArg = args[2]
        outputArg = args[3]
    } else if args.count == 3 {
        textOnly = false
        sourceArg = args[1]
        outputArg = args[2]
    } else {
        throw ExtractionFailure("사용법: stology-extract [--text-only] <입력 파일> <전용 캐시 폴더>")
    }
    let source = URL(fileURLWithPath: sourceArg).standardizedFileURL
    let output = URL(fileURLWithPath: outputArg, isDirectory: true).standardizedFileURL
    let result = try extract(source: source, output: output, textOnly: textOnly)
    let json = try JSONSerialization.data(withJSONObject: result, options: [.sortedKeys, .withoutEscapingSlashes])
    FileHandle.standardOutput.write(json)
    FileHandle.standardOutput.write(Data([10]))
} catch {
    FileHandle.standardError.write(Data("\(error)\n".utf8))
    exit(1)
}
