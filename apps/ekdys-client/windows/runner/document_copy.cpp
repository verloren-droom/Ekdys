#include "document_copy.h"

#include "../../desktop/document_copy.h"

#include <utility>

namespace {
constexpr UINT kDocumentReady = WM_APP + 48;
using Buffer = std::vector<uint8_t>;
}  // namespace

// Only the window thread owns the reply. A worker retains the bytes until
// publication finishes, including when the window closes during the write.
struct DocumentCopy::Work {
  HWND window;
  std::string path;
  Buffer bytes;
  Reply reply;
  PTP_WORK task = nullptr;
  const char* error = nullptr;

  static void CALLBACK Write(PTP_CALLBACK_INSTANCE, void* context, PTP_WORK) {
    auto& work = *static_cast<Work*>(context);
    work.error = ekdys::WriteDocumentCopy(work.path, {work.bytes.data(), work.bytes.size()});
    PostMessageW(work.window, kDocumentReady, 0, 0);
  }

  ~Work() {
    if (task) {
      WaitForThreadpoolWorkCallbacks(task, TRUE);
      CloseThreadpoolWork(task);
    }
    SecureZeroMemory(bytes.data(), bytes.size());
  }
};

DocumentCopy::DocumentCopy() = default;
DocumentCopy::~DocumentCopy() = default;

void DocumentCopy::Start(HWND window, const flutter::EncodableValue* args, Reply reply) {
  const auto* list = args ? std::get_if<flutter::EncodableList>(args) : nullptr;
  if (pending_ || !list || list->size() != 2) {
    reply->Error("document_unavailable");
    return;
  }
  const auto* path = std::get_if<std::string>(&(*list)[0]);
  const auto* bytes = std::get_if<Buffer>(&(*list)[1]);
  if (!path || !bytes || bytes->empty() || bytes->size() > 1024 * 1024) {
    reply->Error("document_unavailable");
    return;
  }
  auto work = std::make_unique<Work>();
  work->task = CreateThreadpoolWork(Work::Write, work.get(), nullptr);
  if (!work->task) {
    reply->Error("document_unavailable");
    return;
  }
  work->window = window;
  work->path = *path;
  work->bytes = *bytes;
  work->reply = std::move(reply);
  pending_ = std::move(work);
  SubmitThreadpoolWork(pending_->task);
}

bool DocumentCopy::HandleMessage(UINT message) {
  if (message != kDocumentReady || !pending_) return false;
  auto work = std::move(pending_);
  WaitForThreadpoolWorkCallbacks(work->task, FALSE);
  if (work->error) {
    work->reply->Error(work->error);
  } else {
    work->reply->Success();
  }
  return true;
}

void DocumentCopy::Close() {
  pending_.reset();
}
