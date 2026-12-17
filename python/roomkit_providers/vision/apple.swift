// Length-delimited RGB in, one JSON response per frame out. No files or network.
import Foundation
import Vision

struct Block: Encodable {
    let text: String
    let confidence: Float
    let rect: [Int]
}

func readExactly(_ count: Int) -> Data? {
    var data = Data()
    while data.count < count {
        let chunk = FileHandle.standardInput.readData(ofLength: count - data.count)
        if chunk.isEmpty { return nil }
        data.append(chunk)
    }
    return data
}

func recognize(_ pixels: Data, width: Int, height: Int) throws -> [Block] {
    guard let source = CGDataProvider(data: pixels as CFData),
          let image = CGImage(width: width, height: height, bitsPerComponent: 8,
            bitsPerPixel: 24, bytesPerRow: width * 3, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGBitmapInfo(rawValue: 0), provider: source, decode: nil,
            shouldInterpolate: false, intent: .defaultIntent)
    else { throw CocoaError(.fileReadCorruptFile) }
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .fast
    request.usesLanguageCorrection = false
    try VNImageRequestHandler(cgImage: image).perform([request])
    return (request.results ?? []).prefix(160).compactMap { observation in
        guard let word = observation.topCandidates(1).first, word.confidence >= 0.5,
              !word.string.isEmpty, word.string.utf8.count <= 160 else { return nil }
        let box = observation.boundingBox
        return Block(text: word.string, confidence: word.confidence, rect: [
            Int(box.minX * CGFloat(width)), Int((1 - box.maxY) * CGFloat(height)),
            Int(ceil(box.width * CGFloat(width))), Int(ceil(box.height * CGFloat(height)))])
    }
}

while let header = readExactly(8) {
    let w = header.prefix(4).reduce(0) { ($0 << 8) + Int($1) }
    let h = header.suffix(4).reduce(0) { ($0 << 8) + Int($1) }
    guard (1...8192).contains(w), (1...8192).contains(h),
          let pixels = readExactly(w * h * 3) else { break }
    autoreleasepool {
        let result = try? JSONEncoder().encode(recognize(pixels, width: w, height: h))
        FileHandle.standardOutput.write(result ?? Data("null".utf8))
        FileHandle.standardOutput.write(Data([10]))
    }
}
