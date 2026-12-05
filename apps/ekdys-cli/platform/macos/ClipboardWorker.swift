// Product helper entry; policy and grants remain in the parent Rust owner.
@main struct ClipboardWorker {
    static func main() { ClipboardTransport.run(makeAdapter: ClipboardAdapter.init) }
}
