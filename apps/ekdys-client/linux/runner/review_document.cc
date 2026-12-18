#include "review_document.h"

#include "../../desktop/review_document.h"

namespace {
// GTask owns the method call and its argument storage until delivery.
struct Request {
  const char* path;
  const char* revision;
  ekdys::Bytes bytes;
  ekdys::DocumentResult result;
};

void Run(GTask* task, gpointer, gpointer data, GCancellable*) {
  auto* request = static_cast<Request*>(data);
  request->result.Run(request->path, request->revision, request->bytes);
  g_task_return_boolean(task, TRUE);
}

void Complete(GObject* source, GAsyncResult* task, gpointer) {
  auto* call = FL_METHOD_CALL(source);
  auto& result = static_cast<Request*>(g_task_get_task_data(G_TASK(task)))->result;
  if (result.error) {
    fl_method_call_respond_error(call, result.error, nullptr, nullptr, nullptr);
    return;
  }
  g_autoptr(FlValue) response = nullptr;
  if (!result.snapshot.empty()) {
    response = fl_value_new_list();
    fl_value_append_take(response, fl_value_new_string(result.revision.c_str()));
    fl_value_append_take(response, fl_value_new_uint8_list(result.snapshot.data(), result.snapshot.size()));
  } else if (!result.revision.empty()) {
    response = fl_value_new_string(result.revision.c_str());
  }
  fl_method_call_respond_success(call, response, nullptr);
}
}  // namespace

void review_document(FlMethodCall* call) {
  auto* args = fl_method_call_get_args(call);
  const bool open = g_str_equal(fl_method_call_get_name(call), "openReviewedDocument");
  const bool save = g_str_equal(fl_method_call_get_name(call), "saveReviewedDocument");
  const size_t count = open ? 1 : save ? 3 : 2;
  if (!args || fl_value_get_type(args) != FL_VALUE_TYPE_LIST || fl_value_get_length(args) != count) {
    fl_method_call_respond_error(call, "document_unavailable", nullptr, nullptr, nullptr);
    return;
  }
  auto* path = fl_value_get_list_value(args, 0);
  auto* revision = save ? fl_value_get_list_value(args, 1) : nullptr;
  auto* bytes = open ? nullptr : fl_value_get_list_value(args, count - 1);
  if (fl_value_get_type(path) != FL_VALUE_TYPE_STRING ||
      (save && (fl_value_get_type(revision) != FL_VALUE_TYPE_STRING || !*fl_value_get_string(revision))) ||
      (!open && (fl_value_get_type(bytes) != FL_VALUE_TYPE_UINT8_LIST || !fl_value_get_length(bytes)))) {
    fl_method_call_respond_error(call, "document_unavailable", nullptr, nullptr, nullptr);
    return;
  }
  g_autoptr(GTask) task = g_task_new(call, nullptr, Complete, nullptr);
  auto* request = new Request{};
  request->path = fl_value_get_string(path);
  request->revision = revision ? fl_value_get_string(revision) : "";
  if (bytes) request->bytes = {fl_value_get_uint8_list(bytes), fl_value_get_length(bytes)};
  g_task_set_task_data(task, request, [](gpointer data) { delete static_cast<Request*>(data); });
  g_task_run_in_thread(task, Run);
}
