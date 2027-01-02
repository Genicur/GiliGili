import Foundation

@_cdecl("giligili_preload_media")
func preloadMedia(_ bytes: UnsafePointer<UInt8>, _ length: Int) {
    MediaPreload.shared.receive(Data(bytes: bytes, count: length))
}

struct PreloadedRange {
    let first: Int64
    let last: Int64
    let length: Int64
    let data: Data
    let partial: Bool
    let consume: (Range<Int>) -> Void

    init?(range: String?, offset: Int64, length: Int64, bytes: Data, consume: @escaping (Range<Int>) -> Void) {
        let parts = (range ?? "bytes=0-").dropFirst(6).split(separator: "-", omittingEmptySubsequences: false)
        guard parts.count == 2, let start = Int64(parts[0]), start >= offset, start < length,
              start - offset < bytes.count, let end = parts[1].isEmpty ? length - 1 : Int64(parts[1]),
              end >= start else { return nil }
        first = start
        last = min(end, length - 1)
        self.length = length
        partial = range != nil
        let skip = Int(first - offset)
        data = Data(bytes.dropFirst(skip).prefix(Int(last - first + 1)))
        self.consume = { interval in consume((skip + interval.lowerBound)..<(skip + interval.upperBound)) }
    }

    var suffix: String? {
        let next = first + Int64(data.count)
        return next <= last ? "bytes=\(next)-\(last)" : nil
    }

    func header(track: String) -> Data {
        var header = partial ? "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes \(first)-\(last)/\(length)\r\n" : "HTTP/1.1 200 OK\r\n"
        header += "Connection: close\r\nCache-Control: no-store\r\nAccept-Ranges: bytes\r\nContent-Type: \(track)/mp4\r\nContent-Length: \(last - first + 1)\r\n\r\n"
        return Data(header.utf8)
    }
}

final class MediaPreload: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    static let shared = MediaPreload()
    private let work = DispatchQueue(label: "giligili.media.preload", qos: .utility)
    private lazy var session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.urlCache = nil
        config.httpCookieStorage = nil
        config.urlCredentialStorage = nil
        config.allowsCellularAccess = false
        config.allowsExpensiveNetworkAccess = false
        config.allowsConstrainedNetworkAccess = false
        config.timeoutIntervalForRequest = 3
        config.timeoutIntervalForResource = 6
        let queue = OperationQueue()
        queue.maxConcurrentOperationCount = 1
        queue.underlyingQueue = work
        return URLSession(configuration: config, delegate: self, delegateQueue: queue)
    }()

    private struct Key: Equatable {
        let url: URL
        let referer: String
        let agent: String
    }

    private final class Job: @unchecked Sendable {
        let ticket: Int
        let key: Key
        let offset: Int64
        let budget: Int
        let position: Int
        let created = ProcessInfo.processInfo.systemUptime
        var task: URLSessionDataTask?
        var redirects = 0
        var bounds: FileBounds?
        var bytes = Data()
        var used = IndexSet()
        var count: Int { position > 0 ? min(budget, IndexedTrack.probeSize) : budget }
        var range: String { "bytes=\(offset)-\(offset + Int64(count) - 1)" }

        init(_ ticket: Int, _ key: Key, _ offset: Int64, _ budget: Int, _ position: Int) {
            self.ticket = ticket
            self.key = key
            self.offset = offset
            self.budget = budget
            self.position = position
        }

        deinit {
            if !bytes.isEmpty {
                NSLog("preload ticket=\(ticket) downloaded=\(bytes.count) used=\(used.count) wasted=\(bytes.count - used.count)")
            }
        }
    }

    private var waiting = [Job]()
    private var active = [Int: Job]()
    private var cache = [Job]()
    private var promoted = 0

    func receive(_ data: Data) {
        work.async {
            guard let message = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
            self.apply(message)
            self.start()
        }
    }

    private func apply(_ message: [String: Any]) {
        if let clear = message["clear"] as? Bool {
            promoted = 0
            cancel { _ in true }
            if clear { cache.removeAll() }
        } else if let id = message["keep"] as? Int {
            promoted = id
            cancel { $0 != id }
            for job in active.values { job.task?.priority = URLSessionTask.highPriority }
        } else if let id = message["cancel"] as? Int {
            cancel { $0 == id }
        } else if let ids = message["retain"] as? [Int] {
            cancel { !ids.contains($0) }
        } else if let id = message["promote"] as? Int {
            promoted = id
            for job in active.values {
                job.task?.priority = job.ticket == promoted ? URLSessionTask.highPriority : URLSessionTask.lowPriority
            }
        } else if let id = message["ticket"] as? Int, id > 0,
                  let media = message["media"] as? [String: Any], let budget = message["budget"] as? [String: Int],
                  let agent = message["userAgent"] as? String, let referer = media["referer"] as? String,
                  !GiliGiliVideoSource.control(agent), !GiliGiliVideoSource.control(referer),
                  let position = media["positionMs"] as? Int, position >= 0 {
            for (track, limit) in [("video", 1024 * 1024), ("audio", 64 * 1024)] {
                guard let raw = media[track] as? String, let url = URL(string: raw), MediaOrigin(url) != nil,
                      let bytes = budget[track + "Bytes"], (1...limit).contains(bytes), waiting.count < 48 else { continue }
                let key = Key(url: url, referer: referer, agent: agent)
                waiting.append(Job(id, key, 0, bytes, position))
            }
        }
    }

    private func cancel(_ remove: (Int) -> Bool) {
        waiting.removeAll { remove($0.ticket) }
        for (id, job) in active where remove(job.ticket) {
            active.removeValue(forKey: id)
            job.task?.cancel()
            job.task = nil
        }
    }

    private func prune() {
        let now = ProcessInfo.processInfo.systemUptime
        cache.removeAll { now - $0.created >= 60 }
        var bytes = cache.reduce(0) { $0 + $1.bytes.count }
        while cache.count > 48 || bytes > 8 * 1024 * 1024 {
            bytes -= cache.removeFirst().bytes.count
        }
    }

    private func start() {
        prune()
        while active.count < 4 && !waiting.isEmpty {
            let job = waiting.remove(at: waiting.firstIndex { $0.ticket == promoted } ?? 0)
            if cache.contains(where: { $0.key == job.key && $0.offset == job.offset && $0.bytes.count >= job.count }) {
                if job.position > 0, let old = cache.last(where: { $0.key == job.key && $0.offset == 0 }) {
                    resume(job, prefix: old)
                }
                continue
            }
            var request = URLRequest(url: job.key.url)
            request.setValue(job.key.agent, forHTTPHeaderField: "User-Agent")
            if !job.key.referer.isEmpty { request.setValue(job.key.referer, forHTTPHeaderField: "Referer") }
            request.setValue(job.range, forHTTPHeaderField: "Range")
            request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
            let task = session.dataTask(with: request)
            task.priority = job.ticket == promoted ? URLSessionTask.highPriority : URLSessionTask.lowPriority
            active[task.taskIdentifier] = job
            job.task = task
            task.resume()
        }
    }

    func lookup(_ source: GiliGiliVideoSource, url: URL, range: String?) -> PreloadedRange? {
        work.sync {
            prune()
            let key = Key(url: url, referer: source.referer, agent: source.userAgent)
            for job in cache.reversed() + Array(active.values) where job.key == key {
                guard let bounds = job.bounds else { continue }
                if let hit = PreloadedRange(range: range, offset: job.offset, length: bounds.length, bytes: job.bytes, consume: { interval in
                    self.work.async { job.used.insert(integersIn: interval) }
                }) { return hit }
            }
            return nil
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        guard let job = active[task.taskIdentifier], job.redirects < 5, let origin = MediaOrigin(job.key.url),
              let url = request.url, MediaOrigin(url)?.reachable(from: [origin], redirect: true) == true,
              var next = task.originalRequest else { completionHandler(nil); return }
        job.redirects += 1
        next.url = url
        completionHandler(next)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        guard let job = active[dataTask.taskIdentifier], let http = response as? HTTPURLResponse,
              http.statusCode == 206, let bounds = FileBounds(http.value(forHTTPHeaderField: "Content-Range") ?? ""),
              bounds.matches(job.range), bounds.length <= 1 << 40,
              http.expectedContentLength < 0 || http.expectedContentLength == bounds.last - bounds.first + 1,
              (http.value(forHTTPHeaderField: "Content-Encoding") ?? "identity").lowercased() == "identity"
        else { completionHandler(.cancel); return }
        job.bounds = bounds
        completionHandler(.allow)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard let job = active[dataTask.taskIdentifier], let bounds = job.bounds,
              job.bytes.count + data.count <= bounds.last - bounds.first + 1 else { dataTask.cancel(); return }
        job.bytes.append(data)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        guard let job = active.removeValue(forKey: task.taskIdentifier) else { return }
        job.task = nil
        defer { start() }
        guard error == nil, let bounds = job.bounds, job.bytes.count == bounds.last - bounds.first + 1 else { return }
        cache.removeAll { $0.key == job.key && $0.offset == job.offset }
        cache.append(job)
        resume(job, prefix: job)
    }

    private func resume(_ job: Job, prefix: Job) {
        guard job.position > 0, job.budget > job.count, let length = prefix.bounds?.length,
              let index = try? IndexedTrack(prefix: Data(prefix.bytes.prefix(job.count)), length: length),
              let offset = index.offset(at: job.position) else { return }
        let start = max(offset, Int64(job.count))
        guard start < length else { return }
        waiting.insert(Job(job.ticket, job.key, start, job.budget - job.count, 0), at: 0)
    }
}

extension IndexedTrack {
    func offset(at milliseconds: Int) -> Int64? {
        var seconds = Double(milliseconds) / 1000
        for fragment in fragments {
            seconds -= Double(fragment.ticks) / Double(timescale)
            if seconds < 0 { return fragment.offset }
        }
        return nil
    }
}
