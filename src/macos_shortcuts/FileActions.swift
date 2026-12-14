import AppIntents
import CryptoKit
import Darwin
import Foundation

// These actions are read-only and have no access to the app's saved profiles.
// A file-backed input is read in chunks, with changes checked on the same handle.
enum InputError: Error, LocalizedError {
    case unsupported, changed, tooLarge

    var errorDescription: String? {
        switch self {
        case .unsupported: return String(localized: "Choose a readable regular file.")
        case .changed: return String(localized: "The file changed during verification.")
        case .tooLarge: return String(localized: "Choose a file up to 2 GiB.")
        }
    }
}

struct FileDigest {
    static let limit = 2 * 1024 * 1024 * 1024

    static func stamp(_ fd: Int32) throws -> stat {
        var value = stat()
        guard fstat(fd, &value) == 0, (value.st_mode & S_IFMT) == S_IFREG, value.st_size >= 0 else {
            throw InputError.unsupported
        }
        guard value.st_size <= limit else { throw InputError.tooLarge }
        return value
    }

    static func read(_ file: IntentFile) throws -> SHA256.Digest {
        try Task.checkCancellation()
        guard let url = file.fileURL else {
            let bytes = file.data
            guard bytes.count <= limit else { throw InputError.tooLarge }
            return SHA256.hash(data: bytes)
        }
        guard url.isFileURL else { throw InputError.unsupported }
        let access = url.startAccessingSecurityScopedResource()
        defer { if access { url.stopAccessingSecurityScopedResource() } }
        let fd = url.withUnsafeFileSystemRepresentation { path in
            path.map { Darwin.open($0, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK) } ?? -1
        }
        guard fd >= 0 else { throw InputError.unsupported }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? handle.close() }
        let before = try stamp(fd)
        var hash = SHA256()
        var left = Int(before.st_size)
        while left > 0 {
            try Task.checkCancellation()
            guard let block = try handle.read(upToCount: min(left, 1024 * 1024)), !block.isEmpty else {
                throw InputError.changed
            }
            hash.update(data: block)
            left -= block.count
        }
        let after = try stamp(fd)
        guard before.st_size == after.st_size,
              before.st_mtimespec.tv_sec == after.st_mtimespec.tv_sec,
              before.st_mtimespec.tv_nsec == after.st_mtimespec.tv_nsec,
              before.st_ctimespec.tv_sec == after.st_ctimespec.tv_sec,
              before.st_ctimespec.tv_nsec == after.st_ctimespec.tv_nsec
        else { throw InputError.changed }
        try Task.checkCancellation()
        return hash.finalize()
    }
}

struct CalculateFileSHA256: AppIntent {
    static var title: LocalizedStringResource = "Calculate SHA-256 with PawCommander"

    @Parameter(title: "File") var file: IntentFile

    func perform() async throws -> some IntentResult & ReturnsValue<String> {
        let hash = try FileDigest.read(file)
        return .result(value: hash.map { String(format: "%02x", $0) }.joined())
    }
}

struct CompareFileDigests: AppIntent {
    static var title: LocalizedStringResource = "Compare Files with PawCommander"

    @Parameter(title: "First file") var first: IntentFile
    @Parameter(title: "Second file") var second: IntentFile

    func perform() async throws -> some IntentResult & ReturnsValue<Bool> {
        let equal = try FileDigest.read(first) == FileDigest.read(second)
        return .result(value: equal)
    }
}

#if !SHORTCUTS_TESTS
import ExtensionFoundation

@main
struct PawFileActions: AppIntentsExtension {}
#endif
