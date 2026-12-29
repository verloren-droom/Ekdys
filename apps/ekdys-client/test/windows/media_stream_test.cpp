#include <windows.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>

#include <flutter/standard_method_codec.h>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <fstream>
#include <iterator>

#include "media_stream.h"

namespace {
using namespace winrt::Windows::Storage::Streams;
using Value = flutter::EncodableValue;

// Withhold replies to reproduce a view disappearing mid-read. No engine or
// output device is needed to exercise the actual WinRT stream and AAC decoder.
class Fixture : public flutter::BinaryMessenger {
 public:
  void SetMessageHandler(const std::string&, flutter::BinaryMessageHandler) override {}

  void Send(const std::string& channel, const uint8_t* message, size_t size,
            flutter::BinaryReply reply) const override {
    const auto& codec = flutter::StandardMethodCodec::GetInstance();
    const auto call = codec.DecodeMethodCall(message, size);
    if (channel != "app.ekdys/media/source" || !call || call->method_name() != "read") {
      throw winrt::hresult_invalid_argument();
    }
    const auto& args = std::get<flutter::EncodableList>(*call->arguments());
    const auto offset = static_cast<size_t>(args.at(1).TryGetLongValue().value());
    const auto count = static_cast<size_t>(args.at(2).TryGetLongValue().value());
    if (args.at(0).TryGetLongValue() != 1 || offset >= data.size() || !count) {
      throw winrt::hresult_invalid_argument();
    }
    if (delay) {
      pending = std::move(reply);
      return;
    }
    const auto* begin = data.data() + offset;
    const Value chunk(std::vector<uint8_t>(begin, begin + std::min(count, data.size() - offset)));
    const auto result = codec.EncodeSuccessEnvelope(&chunk);
    reply(result->data(), result->size());
  }

  std::vector<uint8_t> data;
  bool delay = false;
  mutable flutter::BinaryReply pending;
};

void ExpectCancelled(const auto& read) {
  using winrt::Windows::Foundation::AsyncStatus;
  if (read.wait_for(std::chrono::seconds(5)) == AsyncStatus::Started) {
    throw winrt::hresult_error(E_UNEXPECTED);
  }
  try {
    read.get();
  } catch (const winrt::hresult_canceled&) {
    return;
  }
  throw winrt::hresult_error(E_UNEXPECTED);
}

void VerifyLateReply(Fixture& fixture, const Buffer& buffer) {
  const Value bytes(std::vector<uint8_t>(buffer.Capacity(), 1));
  const auto reply = flutter::StandardMethodCodec::GetInstance().EncodeSuccessEnvelope(&bytes);
  fixture.pending(reply->data(), reply->size());
  fixture.pending = nullptr;
  fixture.delay = false;
  if (buffer.Length() || !std::all_of(buffer.data(), buffer.data() + buffer.Capacity(),
                                    [](uint8_t value) { return value == 0x55; })) {
    throw winrt::hresult_error(E_UNEXPECTED);
  }
}

void VerifyCancellation(Fixture& fixture) {
  fixture.delay = true;
  Buffer buffer(16);
  std::fill_n(buffer.data(), buffer.Capacity(), uint8_t{0x55});
  std::weak_ptr<MediaSourceBytes> weak;
  {
    auto source = std::make_shared<MediaSourceBytes>(&fixture, 1, fixture.data.size());
    weak = source;
    const auto read = source->Read(buffer, 0, buffer.Capacity());
    if (!fixture.pending) throw winrt::hresult_error(E_UNEXPECTED);
    source->Close();
    source->Close();
    ExpectCancelled(read);
  }
  if (!weak.expired()) throw winrt::hresult_error(E_UNEXPECTED);
  VerifyLateReply(fixture, buffer);
}

void ExpectClosed(const auto& operation) {
  try {
    operation();
  } catch (const winrt::hresult_illegal_method_call&) {
    return;
  }
  throw winrt::hresult_error(E_UNEXPECTED);
}

void VerifyCursorCancellation(Fixture& fixture) {
  auto source = std::make_shared<MediaSourceBytes>(&fixture, 1, fixture.data.size());
  const auto cursor = source->Open();
  const auto sibling = cursor.CloneStream();
  const auto cancelRead = [&](const auto& interrupt) {
    fixture.delay = true;
    Buffer buffer(16);
    std::fill_n(buffer.data(), buffer.Capacity(), uint8_t{0x55});
    const auto read = cursor.ReadAsync(buffer, buffer.Capacity(), InputStreamOptions::None);
    if (!fixture.pending) throw winrt::hresult_error(E_UNEXPECTED);
    fixture.delay = false;
    interrupt(read);
    ExpectCancelled(read);
    VerifyLateReply(fixture, buffer);
  };
  cancelRead([](const auto& read) { read.Cancel(); });
  cancelRead([&](const auto&) { cursor.Seek(5); });
  if (cursor.Position() != 5) throw winrt::hresult_error(E_UNEXPECTED);
  cancelRead([&](const auto&) {
    const auto next = cursor.ReadAsync(Buffer(1), 1, InputStreamOptions::None).get();
    if (next.Length() != 1 || next.data()[0] != fixture.data[5]) throw winrt::hresult_error(E_UNEXPECTED);
  });
  cancelRead([&](const auto&) { cursor.Close(); });
  if (cursor.CanRead()) throw winrt::hresult_error(E_UNEXPECTED);
  ExpectClosed([&]() { static_cast<void>(cursor.CloneStream()); });
  ExpectClosed([&]() { static_cast<void>(cursor.GetInputStreamAt(0)); });
  const auto next = sibling.ReadAsync(Buffer(1), 1, InputStreamOptions::None).get();
  if (next.Length() != 1 || next.data()[0] != fixture.data[0]) throw winrt::hresult_error(E_UNEXPECTED);
  source->Close();
}

void VerifyFailedRead(Fixture& fixture) {
  auto source = std::make_shared<MediaSourceBytes>(&fixture, 1, fixture.data.size());
  fixture.delay = true;
  const auto read = source->Read(Buffer(1), 0, 1);
  if (!fixture.pending) throw winrt::hresult_error(E_UNEXPECTED);
  const auto error = flutter::StandardMethodCodec::GetInstance().EncodeErrorEnvelope("media_unavailable");
  fixture.pending(error->data(), error->size());
  fixture.pending = nullptr;
  fixture.delay = false;
  try {
    read.get();
    throw winrt::hresult_error(E_UNEXPECTED);
  } catch (const winrt::hresult_error& failure) {
    if (failure.code() != E_FAIL) throw;
  }
}

void DecodeAudio(Fixture& fixture) {
  auto source = std::make_shared<MediaSourceBytes>(&fixture, 1, fixture.data.size());
  const auto stream = source->Open();
  winrt::com_ptr<IMFByteStream> bytes;
  winrt::check_hresult(MFCreateMFByteStreamOnStreamEx(stream.as<IUnknown>().get(), bytes.put()));
  winrt::com_ptr<IMFSourceReader> reader;
  winrt::check_hresult(MFCreateSourceReaderFromByteStream(bytes.get(), nullptr, reader.put()));
  winrt::com_ptr<IMFMediaType> pcm;
  winrt::check_hresult(MFCreateMediaType(pcm.put()));
  winrt::check_hresult(pcm->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Audio));
  winrt::check_hresult(pcm->SetGUID(MF_MT_SUBTYPE, MFAudioFormat_PCM));
  constexpr DWORD audio = static_cast<DWORD>(MF_SOURCE_READER_FIRST_AUDIO_STREAM);
  winrt::check_hresult(reader->SetCurrentMediaType(audio, nullptr, pcm.get()));
  DWORD flags = 0;
  uint64_t decoded = 0;
  while (!(flags & MF_SOURCE_READERF_ENDOFSTREAM)) {
    winrt::com_ptr<IMFSample> sample;
    winrt::check_hresult(reader->ReadSample(audio, 0, nullptr, &flags, nullptr, sample.put()));
    if (flags & MF_SOURCE_READERF_ERROR) throw winrt::hresult_error(E_FAIL);
    if (!sample) continue;
    DWORD length = 0;
    winrt::check_hresult(sample->GetTotalLength(&length));
    decoded += length;
  }
  if (decoded <= fixture.data.size()) throw winrt::hresult_error(E_FAIL);
  source->Close();
}
}  // namespace

int main() {
  winrt::init_apartment();
  try {
    std::ifstream file("../../tests/fixtures/media/playback.m4a", std::ios::binary);
    Fixture fixture;
    fixture.data.assign(std::istreambuf_iterator<char>(file), std::istreambuf_iterator<char>());
    if (fixture.data.empty()) return 1;
    VerifyCancellation(fixture);
    VerifyCursorCancellation(fixture);
    VerifyFailedRead(fixture);
    std::puts("Verified independent cursors, cancelled reads, late replies and media errors");
    winrt::check_hresult(MFStartup(MF_VERSION));
    DecodeAudio(fixture);
    winrt::check_hresult(MFShutdown());
    std::puts("Verified M4A decoding to PCM through the attachment stream");
  } catch (const winrt::hresult_error& error) {
    std::fprintf(stderr, "Media stream check failed: 0x%08x\n", static_cast<unsigned>(error.code()));
    return 1;
  }
  return 0;
}
