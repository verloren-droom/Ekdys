#include "../../desktop/saved_account.h"

#ifdef EKDYS_LIBSECRET
#include <libsecret/secret.h>

#include <chrono>
#include <condition_variable>
#include <mutex>
#include <thread>

namespace ekdys {
namespace {

using Status = SavedAccount::Status;
constexpr auto kStorageTimeout = std::chrono::seconds(2);
constexpr char kContentType[] = "text/plain";
constexpr char kAttribute[] = "slot";
constexpr char kRemembered[] = "remembered-session";
const SecretSchema kSchema = [] {
  SecretSchema schema{};
  schema.name = "app.ekdys.account";
  schema.attributes[0] = {kAttribute, SECRET_SCHEMA_ATTRIBUTE_STRING};
  return schema;
}();

// The synchronous libsecret calls use their own main contexts. The short-lived
// timer cancels the entire transaction even if a desktop service is stalled.
class StorageDeadline {
 public:
  StorageDeadline()
      : timer_([this] {
          std::unique_lock<std::mutex> lock(mutex_);
          if (!finished_.wait_for(lock, kStorageTimeout, [this] { return done_; })) {
            lock.unlock();
            g_cancellable_cancel(cancellable_);
          }
        }) {}
  ~StorageDeadline() {
    {
      std::lock_guard<std::mutex> lock(mutex_);
      done_ = true;
    }
    finished_.notify_one();
    timer_.join();
    g_object_unref(cancellable_);
  }

  GCancellable* get() const { return cancellable_; }

 private:
  GCancellable* const cancellable_ = g_cancellable_new();
  std::mutex mutex_;
  std::condition_variable finished_;
  bool done_ = false;
  std::thread timer_;
};

struct Items {
  GList* list = nullptr;
  ~Items() { g_list_free_full(list, g_object_unref); }
  SecretItem* Single() const {
    return list && !list->next ? SECRET_ITEM(list->data) : nullptr;
  }
};

class Store {
 public:
  explicit Store(const char* slot = kRemembered) {
    service_ = secret_service_open_sync(SECRET_TYPE_SERVICE, nullptr,
                                        SECRET_SERVICE_NONE, deadline(), nullptr);
    if (!service_) return;
    collection = secret_collection_for_alias_sync(service_, SECRET_COLLECTION_DEFAULT,
                                                   SECRET_COLLECTION_NONE, deadline(), nullptr);
    if (!collection || secret_collection_get_locked(collection)) return;
    attributes = secret_attributes_build(&kSchema, kAttribute, slot, nullptr);
    g_autoptr(GError) error = nullptr;
    items.list = secret_collection_search_sync(collection, &kSchema, attributes,
                                               SECRET_SEARCH_ALL, deadline(), &error);
    if (error || (items.list && !items.Single())) return;
    ready = true;
  }

  ~Store() {
    g_clear_pointer(&attributes, g_hash_table_unref);
    g_clear_object(&collection);
    g_clear_object(&service_);
  }

  GCancellable* deadline() const { return deadline_.get(); }

  SecretValue* Read() const {
    auto* item = items.Single();
    if (!item || secret_item_get_locked(item) ||
        !secret_item_load_secret_sync(item, deadline(), nullptr)) return nullptr;
    return secret_item_get_secret(item);
  }

 private:
  StorageDeadline deadline_;
  SecretService* service_ = nullptr;

 public:
  bool ready = false;
  SecretCollection* collection = nullptr;
  GHashTable* attributes = nullptr;
  Items items;
};

}  // namespace

bool RegistrationKey::LoadOrCreate() {
  Store store("registration-applicant");
  if (!store.ready) return false;
  if (!store.items.list) {
    g_autoptr(SecretValue) key = secret_value_new(
        reinterpret_cast<const char*>(bytes.data()), bytes.size(), "application/octet-stream");
    g_autoptr(SecretItem) item = secret_item_create_sync(
        store.collection, &kSchema, store.attributes, "Ekdys registration", key,
        SECRET_ITEM_CREATE_NONE, store.deadline(), nullptr);
    return item != nullptr;
  }
  g_autoptr(SecretValue) key = store.Read();
  gsize size = 0;
  const auto* data = key ? secret_value_get(key, &size) : nullptr;
  if (!data || size != bytes.size()) return false;
  std::copy_n(data, size, bytes.begin());
  return true;
}

SavedAccount::Status SavedAccount::Read(std::string_view digest, SavedAccount& result) {
  result.Clear();
  Store store;
  if (!store.ready) return Status::unavailable;
  if (!store.items.list) return Status::missing;
  g_autoptr(SecretValue) secret = store.Read();
  if (!secret) return Status::unavailable;
  gsize length = 0;
  const auto* data = secret_value_get(secret, &length);
  // Secret Service implementations can normalize the media type. The fixed
  // record layout is the format check, including the bound profile digest.
  if (!data || !result.Decode({data, length})) return Status::unavailable;
  if (result.digest() == digest) return Status::ready;
  result.Clear();
  return Status::missing;
}

bool SavedAccount::Write(const SavedAccount& account) {
  if (account.data_[0] == 0) return false;
  Store store;
  if (!store.ready) return false;
  g_autoptr(SecretValue) secret = secret_value_new(account.data_.data(), kBytes, kContentType);
  if (auto* item = store.items.Single()) {
    g_autoptr(SecretValue) existing = store.Read();
    SavedAccount validated;
    gsize length = 0;
    const auto* data = existing ? secret_value_get(existing, &length) : nullptr;
    if (!data || !validated.Decode({data, length})) return false;
    return secret_item_set_secret_sync(item, secret, store.deadline(), nullptr);
  }
  g_autoptr(SecretItem) item = secret_item_create_sync(
      store.collection, &kSchema, store.attributes, "Ekdys account session", secret,
      SECRET_ITEM_CREATE_REPLACE, store.deadline(), nullptr);
  return item != nullptr;
}

bool SavedAccount::Remove() {
  Store store;
  if (!store.ready) return false;
  auto* item = store.items.Single();
  return !item || (!secret_item_get_locked(item) &&
                   secret_item_delete_sync(item, store.deadline(), nullptr));
}

}  // namespace ekdys

#else

namespace ekdys {

bool RegistrationKey::LoadOrCreate() { return false; }

SavedAccount::Status SavedAccount::Read(std::string_view, SavedAccount& result) {
  result.Clear();
  return Status::unavailable;
}
bool SavedAccount::Write(const SavedAccount&) { return false; }
bool SavedAccount::Remove() { return false; }

}  // namespace ekdys

#endif
