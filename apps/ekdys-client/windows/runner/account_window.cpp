#include "account_window.h"

#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>

#include "../../desktop/account_controller.h"
#include "../../desktop/account_ffi.h"
#include "resource.h"
#include "utf8.h"

#include <array>
#include <utility>

namespace {
using Value = flutter::EncodableValue;
using ekdys::AccountController;
using ekdys::AccountReply;
using ekdys::AccountRequest;
constexpr UINT kAccountReady = WM_APP + 47;

std::wstring Wide(const std::string& value) {
  const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value.c_str(), -1, nullptr, 0);
  if (length <= 0) return {};
  std::wstring result(length, L'\0');
  MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, value.c_str(), -1, result.data(), length);
  result.pop_back();
  return result;
}

void ReadFields(const Value* arguments, AccountRequest& request) {
  const auto* fields = arguments ? std::get_if<flutter::EncodableMap>(arguments) : nullptr;
  if (!fields) return;
  for (const auto& [key, value] : *fields) {
    const auto* name = std::get_if<std::string>(&key);
    if (!name) continue;
    if (const auto* text = std::get_if<std::string>(&value)) {
      request.labels.emplace(*name, *text);
    } else if (*name == "attempt") {
      request.attempt = value.TryGetLongValue().value_or(0);
    } else if (*name == "switchFrom") {
      request.switch_from = value.TryGetLongValue().value_or(-1);
    } else if (*name == "pixels") {
      if (const auto* pixels = std::get_if<std::vector<uint8_t>>(&value)) request.pixels = *pixels;
    }
  }
}

void ReadSecret(HWND dialog, int field, std::string& secret) {
  std::array<wchar_t, 66> buffer{};
  const int length = GetDlgItemTextW(dialog, field, buffer.data(), static_cast<int>(buffer.size()));
  const int bytes = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, buffer.data(), length,
                                         nullptr, 0, nullptr, nullptr);
  secret.resize(bytes);
  if (bytes) WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, buffer.data(), length,
                                secret.data(), bytes, nullptr, nullptr);
  SecureZeroMemory(buffer.data(), sizeof(buffer));
}
}  // namespace

class AccountWindow::State {
 public:
  State(HWND window, flutter::BinaryMessenger* messenger)
      : window_(window),
        channel_(messenger, "app.ekdys/account", &flutter::StandardMethodCodec::GetInstance()) {
    channel_.SetMethodCallHandler([this](const auto& call, auto result) {
      Handle(call, std::move(result));
    });
  }

  ~State() {
    channel_.SetMethodCallHandler(nullptr);
    CloseForm();
    controller_.reset();
  }

  void Receive() {
    if (controller_) controller_->Receive();
  }

  bool HandleDialog(MSG* message) const {
    return dialog_ && IsDialogMessageW(dialog_, message);
  }

 private:
  void Handle(const flutter::MethodCall<Value>& call,
              std::shared_ptr<flutter::MethodResult<Value>> result) {
    const auto& method = call.method_name();
    if (method == "capabilities") {
      flutter::EncodableList values;
      if (ekdys::AccountInputProtected()) {
        values.emplace_back("ordinarySignIn");
        values.emplace_back("jsonPayloads");
      }
      result->Success(Value(values));
      return;
    }
    if (!ekdys::AccountInputProtected()) {
      result->Error("account_connection_failed");
      return;
    }
    if (!controller_) {
      controller_ = std::make_unique<AccountController>(
          [window = window_] { PostMessageW(window, kAccountReady, 0, 0); },
          [this](const char* name, int64_t attempt, const std::string& id) {
            auto fields = std::make_unique<Value>(attempt);
            if (!id.empty()) {
              fields = std::make_unique<Value>(flutter::EncodableMap{
                  {Value("attempt"), Value(attempt)}, {Value("id"), Value(id)}});
            }
            channel_.InvokeMethod(name, std::move(fields));
          }, [this] { ShowForm(); });
    }
    auto respond = [result, profile = method == "profile"](const AccountReply& reply) {
      if (!reply.error.empty()) result->Error(reply.error);
      else if (reply.json.empty()) result->Success();
      else if (profile) {
        result->Success(Value(flutter::EncodableList{
            Value(reply.json), reply.pixels.empty() ? Value() : Value(reply.pixels)}));
      } else result->Success(Value(reply.json));
    };
    if (method == "cancel") {
      CloseForm();
      controller_->Cancel(respond);
      return;
    }
    auto request = std::make_unique<AccountRequest>();
    request->method = method;
    ReadFields(call.arguments(), *request);
    controller_->Begin(std::move(request), respond);
  }

  void ShowForm() {
    if (!CreateDialogParamW(GetModuleHandleW(nullptr), MAKEINTRESOURCEW(IDD_ACCOUNT),
                            window_, DialogProc, reinterpret_cast<LPARAM>(this))) {
      controller_->Dismiss();
      return;
    }
    EnableWindow(window_, FALSE);
    ShowWindow(dialog_, SW_SHOW);
  }

  static INT_PTR CALLBACK DialogProc(HWND dialog, UINT message, WPARAM word, LPARAM data) {
    if (message == WM_INITDIALOG) {
      auto* self = reinterpret_cast<State*>(data);
      SetWindowLongPtrW(dialog, DWLP_USER, data);
      self->dialog_ = dialog;
      self->Initialize();
      return FALSE;
    }
    auto* self = reinterpret_cast<State*>(GetWindowLongPtrW(dialog, DWLP_USER));
    if (!self) return FALSE;
    if (message == WM_DESTROY) {
      self->dialog_ = nullptr;
      return FALSE;
    }
    if (message == WM_ACTIVATE && LOWORD(word) == WA_INACTIVE) self->MaskAll();
    if (message == WM_CLOSE || (message == WM_COMMAND && LOWORD(word) == IDCANCEL)) {
      self->CloseForm();
      self->controller_->Dismiss();
      return TRUE;
    }
    if (message != WM_COMMAND || HIWORD(word) != BN_CLICKED) return FALSE;
    const int id = LOWORD(word);
    if (id >= IDC_ACCOUNT_FIRST_TOGGLE && id <= IDC_ACCOUNT_THIRD_TOGGLE) {
      const int field = id - IDC_ACCOUNT_FIRST_TOGGLE + IDC_ACCOUNT_FIRST;
      self->Mask(field, SendDlgItemMessageW(dialog, field, EM_GETPASSWORDCHAR, 0, 0) == 0);
      return TRUE;
    }
    if (id != IDOK) return FALSE;
    self->Submit();
    return TRUE;
  }

  void Label(int field, const char* name) {
    const auto& text = controller_->form().labels.at(name);
    SetDlgItemTextW(dialog_, field, Wide(text).c_str());
  }

  void Initialize() {
    const auto& form = controller_->form();
    SetWindowTextW(dialog_, Wide(form.labels.at("title")).c_str());
    DWORD affinity = 0;
    if (GetWindowDisplayAffinity(window_, &affinity) && affinity != WDA_NONE) {
      SetWindowDisplayAffinity(dialog_, affinity);
    }
    Label(IDOK, "submit");
    Label(IDCANCEL, "cancel");
    const bool login = form.method == "signIn";
    for (int field = IDC_ACCOUNT_FIRST; field <= IDC_ACCOUNT_THIRD; ++field) {
      SendDlgItemMessageW(dialog_, field, EM_SETLIMITTEXT, login && field == IDC_ACCOUNT_SECOND ? 255 : 65, 0);
    }
    int focus = IDC_ACCOUNT_FIRST;
    if (login) {
      for (int id : {IDC_ACCOUNT_FIRST, IDC_ACCOUNT_FIRST_LABEL, IDC_ACCOUNT_FIRST_TOGGLE,
                     IDC_ACCOUNT_SECOND_TOGGLE}) ShowWindow(GetDlgItem(dialog_, id), SW_HIDE);
      SetDlgItemTextW(dialog_, IDC_ACCOUNT_ORIGIN, Wide(form.origin).c_str());
      Label(IDC_ACCOUNT_SECOND_LABEL, "id");
      Label(IDC_ACCOUNT_THIRD_LABEL, "password");
      auto* account = GetDlgItem(dialog_, IDC_ACCOUNT_SECOND);
      SendMessageW(account, EM_SETPASSWORDCHAR, 0, 0);
      RECT bounds{16, 67, 238, 85};
      MapDialogRect(dialog_, &bounds);
      MoveWindow(account, bounds.left, bounds.top, bounds.right - bounds.left,
                 bounds.bottom - bounds.top, TRUE);
      SetWindowTextW(account, Wide(form.account).c_str());
      focus = form.account.empty() ? IDC_ACCOUNT_SECOND : IDC_ACCOUNT_THIRD;
    } else {
      ShowWindow(GetDlgItem(dialog_, IDC_ACCOUNT_ORIGIN), SW_HIDE);
      Label(IDC_ACCOUNT_FIRST_LABEL, "currentPassword");
      Label(IDC_ACCOUNT_SECOND_LABEL, "newPassword");
      Label(IDC_ACCOUNT_THIRD_LABEL, "repeatPassword");
      Label(IDC_ACCOUNT_MESSAGE, "invalidPassword");
    }
    MaskAll();
    SetFocus(GetDlgItem(dialog_, focus));
  }

  void Mask(int field, bool hidden) {
    auto* edit = GetDlgItem(dialog_, field);
    SendMessageW(edit, EM_SETPASSWORDCHAR, hidden ? 0x25cf : 0, 0);
    InvalidateRect(edit, nullptr, TRUE);
    Label(field - IDC_ACCOUNT_FIRST + IDC_ACCOUNT_FIRST_TOGGLE, hidden ? "showInput" : "hideInput");
  }

  void MaskAll() {
    if (controller_->form().method != "signIn") {
      Mask(IDC_ACCOUNT_FIRST, true);
      Mask(IDC_ACCOUNT_SECOND, true);
    }
    Mask(IDC_ACCOUNT_THIRD, true);
  }

  void Submit() {
    auto& form = controller_->form();
    std::string repeated;
    if (form.method == "signIn") {
      std::array<wchar_t, 256> account{};
      GetDlgItemTextW(dialog_, IDC_ACCOUNT_SECOND, account.data(), static_cast<int>(account.size()));
      form.account = Utf8FromUtf16(account.data());
      ReadSecret(dialog_, IDC_ACCOUNT_THIRD, form.password);
    } else {
      ReadSecret(dialog_, IDC_ACCOUNT_FIRST, form.password);
      ReadSecret(dialog_, IDC_ACCOUNT_SECOND, form.replacement);
      ReadSecret(dialog_, IDC_ACCOUNT_THIRD, repeated);
    }
    const char* error = form.Validate(repeated);
    if (!repeated.empty()) SecureZeroMemory(repeated.data(), repeated.size());
    if (error) {
      form.ClearPasswords();
      Label(IDC_ACCOUNT_MESSAGE, error);
      return;
    }
    CloseForm();
    controller_->Submit();
  }

  void CloseForm() {
    if (!dialog_) return;
    for (int field = IDC_ACCOUNT_FIRST; field <= IDC_ACCOUNT_THIRD; ++field) {
      SetDlgItemTextW(dialog_, field, L"");
      SendDlgItemMessageW(dialog_, field, EM_EMPTYUNDOBUFFER, 0, 0);
    }
    EnableWindow(window_, TRUE);
    DestroyWindow(dialog_);
    dialog_ = nullptr;
  }

  HWND window_;
  HWND dialog_ = nullptr;
  flutter::MethodChannel<Value> channel_;
  std::unique_ptr<AccountController> controller_;
};

AccountWindow::AccountWindow(HWND window, flutter::BinaryMessenger* messenger)
    : state_(std::make_unique<State>(window, messenger)) {}
AccountWindow::~AccountWindow() = default;

bool AccountWindow::HandleMessage(UINT message) {
  if (message != kAccountReady) return false;
  state_->Receive();
  return true;
}

bool AccountWindow::HandleDialog(MSG* message) const {
  return state_->HandleDialog(message);
}
