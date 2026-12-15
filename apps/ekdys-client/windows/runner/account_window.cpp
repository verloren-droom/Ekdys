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
using ekdys::AccountEmail;
using ekdys::AccountForm;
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
    } else if (*name == "emailLabels") {
      if (const auto* labels = std::get_if<flutter::EncodableMap>(&value)) {
        for (const auto& [label, localized] : *labels) {
          const auto* id = std::get_if<std::string>(&label);
          const auto* translation = std::get_if<std::string>(&localized);
          if (id && translation) request.email_labels.emplace(*id, *translation);
        }
      }
    } else if (*name == "mailConfigured") {
      if (const auto* configured = std::get_if<bool>(&value)) {
        request.email.available = true;
        request.email.configured = *configured;
      }
    } else if (*name == "approvalRequired") {
      if (const auto* required = std::get_if<bool>(&value)) request.email.approval_required = *required;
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
  std::array<wchar_t, AccountForm::kPasswordLimit + 1> buffer{};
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
        for (const auto* capability : ekdys::kAccountCapabilities) values.emplace_back(capability);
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
    if (dialog_) {
      EnableWindow(dialog_, TRUE);
      return Initialize();
    }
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
    if (self->updating_) return message == WM_CLOSE;
    if (message == WM_ACTIVATE && LOWORD(word) == WA_INACTIVE) self->MaskAll();
    if (message == WM_CLOSE || (message == WM_COMMAND && LOWORD(word) == IDCANCEL)) {
      self->CloseForm();
      self->controller_->Dismiss();
      return TRUE;
    }
    if (message == WM_TIMER && word == 1) {
      self->Tick();
      return TRUE;
    }
    if (message != WM_COMMAND) return FALSE;
    const int id = LOWORD(word);
    if (id == IDC_ACCOUNT_FIRST && HIWORD(word) == EN_CHANGE) {
      auto& email = self->controller_->form().email;
      if (email.active() && !email.verifying()) {
        email.Edit(self->ReadAccount());
        self->UpdateEmail();
      }
      return FALSE;
    }
    if (HIWORD(word) != BN_CLICKED) return FALSE;
    if (id >= IDC_ACCOUNT_LOGIN && id <= IDC_ACCOUNT_RECOVER) {
      auto& form = self->controller_->form();
      auto page = static_cast<AccountEmail::Page>(id - IDC_ACCOUNT_LOGIN);
      if (!form.email.enabled || form.email.verifying() || form.email.page == page) return TRUE;
      if (!form.email.active()) form.account = self->ReadAccount();
      form.email.Select(page);
      self->Initialize();
      return TRUE;
    }
    if (id >= IDC_ACCOUNT_FIRST_TOGGLE && id <= IDC_ACCOUNT_THIRD_TOGGLE) {
      const int field = id - IDC_ACCOUNT_FIRST_TOGGLE + IDC_ACCOUNT_FIRST;
      self->Mask(field, SendDlgItemMessageW(dialog, field, EM_GETPASSWORDCHAR, 0, 0) == 0);
      return TRUE;
    }
    if (id != IDOK) return FALSE;
    self->Submit();
    return TRUE;
  }

  void Label(int field, const std::string& name) {
    const auto& text = controller_->form().Text(name);
    SetDlgItemTextW(dialog_, field, Wide(text).c_str());
  }

  std::string ReadAccount() const {
    std::array<wchar_t, AccountForm::kNameLimit + 1> account{};
    GetDlgItemTextW(dialog_, IDC_ACCOUNT_FIRST, account.data(), static_cast<int>(account.size()));
    return Utf8FromUtf16(account.data());
  }

  void UpdateEmail() {
    const auto& email = controller_->form().email;
    if (email.notice.empty()) SetDlgItemTextW(dialog_, IDC_ACCOUNT_MESSAGE, L"");
    else Label(IDC_ACCOUNT_MESSAGE, email.notice);
    Label(IDOK, email.Primary());
    EnableWindow(GetDlgItem(dialog_, IDOK), email.can_submit());
    SetDlgItemTextW(dialog_, IDC_ACCOUNT_COUNTDOWN, email.verifying() ?
        Wide(email.Countdown(controller_->form().Text("codeExpires"))).c_str() : L"");
    if (email.verifying() || email.waiting()) {
      SetTimer(dialog_, 1, 1000, nullptr);
    } else {
      KillTimer(dialog_, 1);
    }
  }

  void Tick() {
    const auto& form = controller_->form();
    if (form.email.due(GetForegroundWindow() == dialog_)) {
      SubmitEmail();
    } else if (form.email.verifying()) {
      const auto text = form.email.Countdown(form.Text("codeExpires"));
      SetDlgItemTextW(dialog_, IDC_ACCOUNT_COUNTDOWN, Wide(text).c_str());
    }
  }

  void Initialize() {
    updating_ = true;
    ClearFields();
    const auto& form = controller_->form();
    SetWindowTextW(dialog_, Wide(form.labels.at("title")).c_str());
    DWORD affinity = 0;
    if (GetWindowDisplayAffinity(window_, &affinity) && affinity != WDA_NONE) {
      SetWindowDisplayAffinity(dialog_, affinity);
    }
    Label(IDOK, "submit");
    Label(IDCANCEL, "cancel");
    const auto fields = form.Form();
    SetDlgItemTextW(dialog_, IDC_ACCOUNT_ORIGIN, Wide(form.origin).c_str());
    ShowWindow(GetDlgItem(dialog_, IDC_ACCOUNT_ORIGIN), form.origin.empty() ? SW_HIDE : SW_SHOW);
    for (int i = 0; i < 3; ++i) {
      auto* tab = GetDlgItem(dialog_, IDC_ACCOUNT_LOGIN + i);
      ShowWindow(tab, form.email.enabled ? SW_SHOW : SW_HIDE);
      if (form.email.enabled) {
        Label(IDC_ACCOUNT_LOGIN + i, AccountEmail::tabs[i]);
        EnableWindow(tab, !form.email.verifying());
        SendMessageW(tab, BM_SETCHECK, static_cast<int>(form.email.page) == i ? BST_CHECKED : BST_UNCHECKED, 0);
      }
      const bool visible = i < fields.size();
      ShowWindow(GetDlgItem(dialog_, IDC_ACCOUNT_FIRST_LABEL + i), visible ? SW_SHOW : SW_HIDE);
      ShowWindow(GetDlgItem(dialog_, IDC_ACCOUNT_FIRST + i), visible ? SW_SHOW : SW_HIDE);
      ShowWindow(GetDlgItem(dialog_, IDC_ACCOUNT_FIRST_TOGGLE + i), visible && fields.secret(i) ? SW_SHOW : SW_HIDE);
      if (!visible) continue;
      Label(IDC_ACCOUNT_FIRST_LABEL + i, fields.labels[i]);
      const int limit = fields.secret(i) ? AccountForm::kPasswordLimit : AccountForm::kNameLimit;
      SendDlgItemMessageW(dialog_, IDC_ACCOUNT_FIRST + i, EM_SETLIMITTEXT, limit, 0);
    }
    auto* account = GetDlgItem(dialog_, IDC_ACCOUNT_FIRST);
    RECT bounds{}, aligned{};
    GetWindowRect(account, &bounds);
    GetWindowRect(GetDlgItem(dialog_, fields.public_first ? IDC_ACCOUNT_FIRST_TOGGLE : IDC_ACCOUNT_SECOND), &aligned);
    SetWindowPos(account, nullptr, 0, 0, aligned.right - bounds.left, bounds.bottom - bounds.top,
                 SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    if (fields.public_first) {
      SendMessageW(account, EM_SETPASSWORDCHAR, 0, 0);
      SetWindowTextW(account, Wide(form.email.active() ? form.email.mailbox : form.account).c_str());
    }
    if (form.method == "changePassword") Label(IDC_ACCOUNT_MESSAGE, "invalidPassword");
    if (form.email.enabled) UpdateEmail();
    MaskAll();
    SetFocus(GetDlgItem(dialog_, IDC_ACCOUNT_FIRST + fields.focus));
    updating_ = false;
  }

  void Mask(int field, bool hidden) {
    auto* edit = GetDlgItem(dialog_, field);
    SendMessageW(edit, EM_SETPASSWORDCHAR, hidden ? 0x25cf : 0, 0);
    InvalidateRect(edit, nullptr, TRUE);
    Label(field - IDC_ACCOUNT_FIRST + IDC_ACCOUNT_FIRST_TOGGLE, hidden ? "showInput" : "hideInput");
  }

  void MaskAll() {
    const auto fields = controller_->form().Form();
    for (int i = 0; i < fields.size(); ++i) {
      if (fields.secret(i)) Mask(IDC_ACCOUNT_FIRST + i, true);
    }
  }

  void Submit() {
    auto& form = controller_->form();
    std::string repeated;
    if (!form.email.can_submit()) return;
    const auto fields = form.Form();
    if (fields.size() == 2) {
      form.account = ReadAccount();
      ReadSecret(dialog_, IDC_ACCOUNT_SECOND, form.password);
    } else if (!fields.public_first) {
      ReadSecret(dialog_, IDC_ACCOUNT_FIRST, form.password);
      ReadSecret(dialog_, IDC_ACCOUNT_SECOND, form.replacement);
      ReadSecret(dialog_, IDC_ACCOUNT_THIRD, repeated);
    }
    const char* error = form.Validate(repeated);
    if (!repeated.empty()) SecureZeroMemory(repeated.data(), repeated.size());
    if (error) {
      Label(IDC_ACCOUNT_MESSAGE, error);
      return;
    }
    if (form.email.active()) return SubmitEmail();
    CloseForm();
    controller_->Submit();
  }

  void SubmitEmail() {
    updating_ = true;
    KillTimer(dialog_, 1);
    if (controller_->form().email.verifying()) ClearFields();
    EnableWindow(dialog_, FALSE);
    controller_->Submit();
  }

  void ClearFields() {
    for (int field = IDC_ACCOUNT_FIRST; field <= IDC_ACCOUNT_THIRD; ++field) {
      SetDlgItemTextW(dialog_, field, L"");
      SendDlgItemMessageW(dialog_, field, EM_EMPTYUNDOBUFFER, 0, 0);
    }
  }

  void CloseForm() {
    if (!dialog_) return;
    updating_ = true;
    KillTimer(dialog_, 1);
    ClearFields();
    EnableWindow(window_, TRUE);
    DestroyWindow(dialog_);
    dialog_ = nullptr;
  }

  HWND window_;
  HWND dialog_ = nullptr;
  bool updating_ = false;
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
