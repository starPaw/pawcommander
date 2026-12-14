import AppIntents
import Foundation

@main
struct VerifyActions {
    static func main() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let source = root.appendingPathComponent("source.txt")
        let bytes = Data("abc".utf8)
        try bytes.write(to: source, options: .withoutOverwriting)
        let checksum = CalculateFileSHA256()
        checksum.file = IntentFile(fileURL: source)
        let actual = try await checksum.perform().value
        precondition(actual == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        let compare = CompareFileDigests()
        compare.first = IntentFile(fileURL: source)
        compare.second = IntentFile(data: bytes, filename: "other.txt")
        let same = try await compare.perform().value
        precondition(same == true)
        compare.second = IntentFile(data: Data("abd".utf8), filename: "other.txt")
        let different = try await compare.perform().value
        precondition(different == false)
        let link = root.appendingPathComponent("alias")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: source)
        for bad in [root, link, root.appendingPathComponent("missing")] {
            do {
                _ = try FileDigest.read(IntentFile(fileURL: bad))
                preconditionFailure("An invalid input was accepted")
            } catch InputError.unsupported {}
        }
        let unchanged = try Data(contentsOf: source)
        precondition(unchanged == bytes)
        print("SHA-256, identical and different files, refusal of invalid inputs and source integrity passed.")
    }
}
