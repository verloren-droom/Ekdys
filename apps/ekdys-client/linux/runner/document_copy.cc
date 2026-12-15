#include "document_copy.h"

#include "../../desktop/document_copy.h"

namespace {
// GTask retains the method call and its immutable argument storage through delivery.
struct Request {
  const char* path;
  ekdys::Bytes bytes;
  const char* error = nullptr;
};

void Write(GTask* task, gpointer, gpointer data, GCancellable*) {
  auto* request = static_cast<Request*>(data);
  request->error = ekdys::WriteDocumentCopy(request->path, request->bytes);
  g_task_return_boolean(task, TRUE);
}

void Complete(GObject* source, GAsyncResult* result, gpointer) {
  auto* call = FL_METHOD_CALL(source);
  auto* request = static_cast<Request*>(g_task_get_task_data(G_TASK(result)));
  if (request->error) {
    fl_method_call_respond_error(call, request->error, nullptr, nullptr, nullptr);
  } else {
    fl_method_call_respond_success(call, nullptr, nullptr);
  }
}
}  // namespace

void write_document_copy(FlMethodCall* call) {
  auto* args = fl_method_call_get_args(call);
  if (!args || fl_value_get_type(args) != FL_VALUE_TYPE_LIST ||
      fl_value_get_length(args) != 2 ||
      fl_value_get_type(fl_value_get_list_value(args, 0)) != FL_VALUE_TYPE_STRING ||
      fl_value_get_type(fl_value_get_list_value(args, 1)) != FL_VALUE_TYPE_UINT8_LIST) {
    fl_method_call_respond_error(call, "document_unavailable", nullptr, nullptr, nullptr);
    return;
  }
  auto* path = fl_value_get_list_value(args, 0);
  auto* bytes = fl_value_get_list_value(args, 1);
  g_autoptr(GTask) task = g_task_new(call, nullptr, Complete, nullptr);
  auto* request = new Request{fl_value_get_string(path),
                              {fl_value_get_uint8_list(bytes), fl_value_get_length(bytes)}};
  g_task_set_task_data(task, request, [](gpointer data) { delete static_cast<Request*>(data); });
  g_task_run_in_thread(task, Write);
}
