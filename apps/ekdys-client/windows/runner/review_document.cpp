#include "review_document.h"

#include "../../desktop/review_document.h"

#include <utility>

namespace {
constexpr UINT kDocumentReady = WM_APP + 48;
using Buffer = std::vector<uint8_t>;
using Value = flutter::EncodableValue;
}  // namespace

// Only the window thread owns the reply. A worker retains the bytes until
// publication finishes, including when the window closes during the write.
struct ReviewDocument::Work {
  HWND window;
  std::string path;
  Buffer bytes;
  Reply reply;
  PTP_WORK task = nullptr;
  std::string expected;
  ekdys::DocumentResult result;

  static void CALLBACK Run(PTP_CALLBACK_INSTANCE, void* context, PTP_WORK) {
    auto& work = *static_cast<Work*>(context);
    work.result.Run(work.path, work.expected, {work.bytes.data(), work.bytes.size()});
    PostMessageW(work.window, kDocumentReady, 0, 0);
  }

  ~Work() {
    if (task) {
      WaitForThreadpoolWorkCallbacks(task, TRUE);
      CloseThreadpoolWork(task);
    }
    if (!bytes.empty()) SecureZeroMemory(bytes.data(), bytes.size());
  }
};

ReviewDocument::ReviewDocument() = default;
ReviewDocument::~ReviewDocument() = default;

void ReviewDocument::Start(HWND window, const std::string& method, const Value* args, Reply reply) {
  const auto* list = args ? std::get_if<flutter::EncodableList>(args) : nullptr;
  const bool open = method == "openReviewedDocument";
  const bool save = method == "saveReviewedDocument";
  const size_t count = open ? 1u : save ? 3u : 2u;
  if (pending_ || !list || list->size() != count) {
    reply->Error("document_unavailable");
    return;
  }
  const auto* path = std::get_if<std::string>(&(*list)[0]);
  const auto* bytes = open ? nullptr : std::get_if<Buffer>(&list->back());
  const auto* revision = save ? std::get_if<std::string>(&(*list)[1]) : nullptr;
  if (!path || (save && (!revision || revision->empty())) ||
      (!open && (!bytes || bytes->empty() || bytes->size() > 1024 * 1024))) {
    reply->Error("document_unavailable");
    return;
  }
  auto work = std::make_unique<Work>();
  work->task = CreateThreadpoolWork(Work::Run, work.get(), nullptr);
  if (!work->task) {
    reply->Error("document_unavailable");
    return;
  }
  work->window = window;
  work->path = *path;
  if (bytes) work->bytes = *bytes;
  if (revision) work->expected = *revision;
  work->reply = std::move(reply);
  pending_ = std::move(work);
  SubmitThreadpoolWork(pending_->task);
}

bool ReviewDocument::HandleMessage(UINT message) {
  if (message != kDocumentReady || !pending_) return false;
  auto work = std::move(pending_);
  WaitForThreadpoolWorkCallbacks(work->task, FALSE);
  auto& result = work->result;
  if (result.error) {
    work->reply->Error(result.error);
  } else if (!result.snapshot.empty()) {
    flutter::EncodableList fields;
    fields.emplace_back(result.revision);
    fields.emplace_back(std::move(result.snapshot));
    Value response(std::move(fields));
    work->reply->Success(response);
    auto& snapshot = std::get<Buffer>(std::get<flutter::EncodableList>(response).back());
    SecureZeroMemory(snapshot.data(), snapshot.size());
  } else if (!result.revision.empty()) {
    work->reply->Success(Value(result.revision));
  } else {
    work->reply->Success();
  }
  return true;
}

void ReviewDocument::Close() {
  pending_.reset();
}
