#include "platform/windows/window_capture.h"

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif

#include <windows.h>

#include <d3d11.h>
#include <dxgi.h>
#include <inspectable.h>
#include <roapi.h>
#include <windows.graphics.capture.interop.h>
#include <windows.graphics.directx.direct3d11.interop.h>

#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Graphics.Capture.h>
#include <winrt/Windows.Graphics.DirectX.Direct3D11.h>
#include <winrt/Windows.Graphics.DirectX.h>
#include <winrt/Windows.Graphics.h>
#include <winrt/base.h>

#include <QUuid>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstring>
#include <mutex>
#include <thread>
#include <vector>

namespace {

QString winrtText(const char* what, const winrt::hresult_error& error)
{
    return QStringLiteral("%1 failed: %2")
        .arg(QString::fromLatin1(what), QString::fromWCharArray(error.message().c_str()));
}

QString lastErrorText(const char* what)
{
    return QStringLiteral("%1 failed (Win32 error %2)")
        .arg(QString::fromLatin1(what))
        .arg(GetLastError());
}

bool writeAll(HANDLE pipe, const uint8_t* data, size_t size)
{
    while (size > 0) {
        const DWORD chunk = static_cast<DWORD>(std::min<size_t>(size, 1u << 20));
        DWORD written = 0;
        if (!WriteFile(pipe, data, chunk, &written, nullptr) || written == 0)
            return false;
        data += written;
        size -= written;
    }
    return true;
}

struct CaptureState {
    winrt::com_ptr<ID3D11Device> device;
    winrt::com_ptr<ID3D11DeviceContext> context;
    winrt::com_ptr<ID3D11Texture2D> staging;
    UINT stagingWidth = 0;
    UINT stagingHeight = 0;

    using Frame = winrt::Windows::Graphics::Capture::Direct3D11CaptureFrame;
    std::mutex frameMutex;
    Frame pending{nullptr};
    std::vector<uint8_t> latest;

    std::mutex errorMutex;
    QString error;
    bool loggedSizeMismatch = false;

    HANDLE pipe = INVALID_HANDLE_VALUE;
    int targetWidth = 0;
    int targetHeight = 0;
    int fps = 30;
    std::atomic<bool> running{true};

    void fail(const QString& message)
    {
        std::lock_guard<std::mutex> lock(errorMutex);
        if (error.isEmpty())
            error = message;
        running = false;
    }

    void copyFrame(const Frame& frame)
    {
        if (!running)
            return;

        const winrt::Windows::Graphics::SizeInt32 content = frame.ContentSize();
        if (content.Width <= 0 || content.Height <= 0)
            return;

        const auto surface = frame.Surface();
        const auto access =
            surface.as<::Windows::Graphics::DirectX::Direct3D11::IDirect3DDxgiInterfaceAccess>();
        winrt::com_ptr<ID3D11Texture2D> texture;
        winrt::check_hresult(access->GetInterface(IID_PPV_ARGS(texture.put())));

        D3D11_TEXTURE2D_DESC description{};
        texture->GetDesc(&description);
        if (description.Width == 0 || description.Height == 0)
            return;

        if (!staging || stagingWidth != description.Width || stagingHeight != description.Height) {
            D3D11_TEXTURE2D_DESC stagingDescription{};
            stagingDescription.Width = description.Width;
            stagingDescription.Height = description.Height;
            stagingDescription.MipLevels = 1;
            stagingDescription.ArraySize = 1;
            stagingDescription.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
            stagingDescription.SampleDesc.Count = 1;
            stagingDescription.Usage = D3D11_USAGE_STAGING;
            stagingDescription.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            staging = nullptr;
            winrt::check_hresult(
                device->CreateTexture2D(&stagingDescription, nullptr, staging.put()));
            stagingWidth = description.Width;
            stagingHeight = description.Height;
        }

        const size_t targetBytes =
            static_cast<size_t>(targetWidth) * static_cast<size_t>(targetHeight) * 4;
        if (latest.size() != targetBytes)
            latest.resize(targetBytes);
        context->CopyResource(staging.get(), texture.get());
        D3D11_MAPPED_SUBRESOURCE mapped{};
        winrt::check_hresult(context->Map(staging.get(), 0, D3D11_MAP_READ, 0, &mapped));

        {
            const UINT copyWidth =
                std::min<UINT>(description.Width, std::min(content.Width, targetWidth));
            const UINT copyHeight =
                std::min<UINT>(description.Height, std::min(content.Height, targetHeight));
            const size_t targetRow = static_cast<size_t>(targetWidth) * 4;
            const size_t sourceRow = static_cast<size_t>(copyWidth) * 4;

            if (copyWidth != static_cast<UINT>(targetWidth)
                || copyHeight != static_cast<UINT>(targetHeight)) {
                std::fill(latest.begin(), latest.end(), 0);
                if (content.Width != targetWidth || content.Height != targetHeight) {
                    std::lock_guard<std::mutex> errorLock(errorMutex);
                    if (!loggedSizeMismatch) {
                        loggedSizeMismatch = true;
                        error = QStringLiteral(
                                    "the window is %1x%2 but the recording is %3x%4; "
                                    "the frame is cropped or letterboxed")
                                    .arg(content.Width)
                                    .arg(content.Height)
                                    .arg(targetWidth)
                                    .arg(targetHeight);
                    }
                }
            }

            const auto* source = static_cast<const uint8_t*>(mapped.pData);
            for (UINT row = 0; row < copyHeight; ++row) {
                std::memcpy(latest.data() + row * targetRow,
                            source + static_cast<size_t>(row) * mapped.RowPitch,
                            sourceRow);
            }
        }

        context->Unmap(staging.get(), 0);
    }
};

} // namespace

namespace Platform {

struct WindowCaptureSource::Impl {
    quintptr windowId = 0;
    QSize size;
    int fps = 30;
    QString pipePath;
    HANDLE pipe = INVALID_HANDLE_VALUE;
    std::shared_ptr<CaptureState> state;
    std::thread thread;

    std::mutex initMutex;
    std::condition_variable initChanged;
    bool startRequested = false;
    bool initDone = false;
    bool initOk = false;
    bool systemBorder = true;
    QString initError;

    void signalInit(bool ok, const QString& error)
    {
        {
            std::lock_guard<std::mutex> lock(initMutex);
            initDone = true;
            initOk = ok;
            initError = error;
        }
        initChanged.notify_all();
    }
};

} // namespace

namespace Platform {

WindowCaptureSource::WindowCaptureSource()
    : d(std::make_unique<Impl>())
{
}

WindowCaptureSource::~WindowCaptureSource()
{
    stop();
}

bool WindowCaptureSource::supported(QString* error)
{
    static const QString supportError = [] {
        try {
            if (!winrt::Windows::Graphics::Capture::GraphicsCaptureSession::IsSupported())
                return QStringLiteral("Window Graphics Capture is not supported");
            return QString();
        } catch (const winrt::hresult_error& failure) {
            return winrtText("Window Graphics Capture", failure);
        }
    }();
    if (!supportError.isEmpty()) {
        if (error)
            *error = supportError;
        return false;
    }
    return true;
}

bool WindowCaptureSource::prepare(quintptr windowId, const QSize& size, int fps, QString* error)
{
    stop();
    d->windowId = windowId;
    d->size = size;
    d->fps = std::max(1, fps);

    if (!windowId || !IsWindow(reinterpret_cast<HWND>(windowId))) {
        if (error)
            *error = QStringLiteral("the window is no longer available");
        return false;
    }
    if (size.width() < 2 || size.height() < 2) {
        if (error)
            *error = QStringLiteral("the window is too small to capture");
        return false;
    }
    if (!supported(error))
        return false;

    const QString suffix =
        QUuid::createUuid().toString(QUuid::WithoutBraces).remove(QLatin1Char('-'));
    d->pipePath = QStringLiteral("\\\\.\\pipe\\apexshot-window-%1-%2")
                      .arg(GetCurrentProcessId())
                      .arg(suffix);
    const std::wstring pipeName = d->pipePath.toStdWString();
    d->pipe = CreateNamedPipeW(pipeName.c_str(),
                               PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                               PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                               1,
                               4 * 1024 * 1024,
                               0,
                               0,
                               nullptr);
    if (d->pipe == INVALID_HANDLE_VALUE) {
        if (error)
            *error = lastErrorText("CreateNamedPipe");
        return false;
    }

    auto state = std::make_shared<CaptureState>();
    state->pipe = d->pipe;
    state->targetWidth = d->size.width();
    state->targetHeight = d->size.height();
    state->fps = d->fps;
    d->state = state;

    {
        std::lock_guard<std::mutex> lock(d->initMutex);
        d->startRequested = false;
        d->initDone = false;
        d->initOk = false;
        d->initError.clear();
    }

    Impl* impl = d.get();
    d->thread = std::thread([impl, state] {
        try {
            winrt::init_apartment(winrt::apartment_type::multi_threaded);

            const HRESULT deviceResult =
                D3D11CreateDevice(nullptr,
                                  D3D_DRIVER_TYPE_HARDWARE,
                                  nullptr,
                                  D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                                  nullptr,
                                  0,
                                  D3D11_SDK_VERSION,
                                  state->device.put(),
                                  nullptr,
                                  state->context.put());
            winrt::check_hresult(deviceResult);

            const auto dxgiDevice = state->device.as<IDXGIDevice>();
            winrt::com_ptr<IInspectable> inspectable;
            winrt::check_hresult(
                CreateDirect3D11DeviceFromDXGIDevice(dxgiDevice.get(), inspectable.put()));
            const auto direct3DDevice =
                inspectable.as<winrt::Windows::Graphics::DirectX::Direct3D11::IDirect3DDevice>();

            auto interop =
                winrt::get_activation_factory<winrt::Windows::Graphics::Capture::GraphicsCaptureItem,
                                              IGraphicsCaptureItemInterop>();
            winrt::Windows::Graphics::Capture::GraphicsCaptureItem item{nullptr};
            winrt::check_hresult(interop->CreateForWindow(
                reinterpret_cast<HWND>(impl->windowId),
                winrt::guid_of<ABI::Windows::Graphics::Capture::IGraphicsCaptureItem>(),
                winrt::put_abi(item)));
            if (!item)
                throw winrt::hresult_error(E_FAIL, L"the window has no capture item");

            auto framePool =
                winrt::Windows::Graphics::Capture::Direct3D11CaptureFramePool::CreateFreeThreaded(
                    direct3DDevice,
                    winrt::Windows::Graphics::DirectX::DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    3, // one being read, one pending, one for the compositor
                    item.Size());
            auto session = framePool.CreateCaptureSession(item);
            session.IsCursorCaptureEnabled(false);

            // Prefer the mask's orange outline. Older systems and policies
            // that require the OS indicator must still be able to record.
            impl->systemBorder = true;
            try {
                if (auto border = session.try_as<
                        winrt::Windows::Graphics::Capture::IGraphicsCaptureSession3>()) {
                    border.IsBorderRequired(false);
                    impl->systemBorder = border.IsBorderRequired();
                }
            } catch (const winrt::hresult_error&) {
                // Borderless capture isn't available to this process.
            }

            const auto handler =
                [state](const winrt::Windows::Graphics::Capture::Direct3D11CaptureFramePool& sender,
                        const winrt::Windows::Foundation::IInspectable&) {
                    try {
                        // Never wait on the GPU in the arrival callback. A fast
                        // display may deliver several frames per recording tick.
                        auto frame = sender.TryGetNextFrame();
                        if (frame) {
                            std::lock_guard<std::mutex> lock(state->frameMutex);
                            std::swap(state->pending, frame);
                        }
                    } catch (const winrt::hresult_error& failure) {
                        state->fail(winrtText("reading a captured frame", failure));
                    } catch (...) {
                        state->fail(QStringLiteral("reading a captured frame failed"));
                    }
                };
            const auto token = framePool.FrameArrived(handler);

            impl->signalInit(true, QString());
            // Prepare the device and pool during countdown, but never start
            // capturing (or block on a pipe client) until the user commits.
            {
                std::unique_lock<std::mutex> lock(impl->initMutex);
                impl->initChanged.wait(lock, [&] {
                    return impl->startRequested || !state->running;
                });
            }
            const BOOL connected = state->running && ConnectNamedPipe(state->pipe, nullptr);
            if (!state->running) {
                // Cancelled during countdown.
            } else if (!connected && GetLastError() != ERROR_PIPE_CONNECTED) {
                state->fail(lastErrorText("ConnectNamedPipe"));
            } else {
                session.StartCapture();
                // ffmpeg times the piped frames by counting them, so every tick
                // has to put a frame in the pipe. The interval is exact, and a
                // write that stalls is caught up with repeats of the frame rather
                // than skipped, or the video would fall behind the real clock
                // the cursor is timed on. Only a stall past a second gives up
                // the missed ticks.
                const int fps = std::max(1, state->fps);
                const auto interval = std::chrono::nanoseconds(1000000000LL / fps);
                auto next = std::chrono::steady_clock::now();
                const auto& frame = state->latest;
                bool failed = false;
                while (state->running && !failed) {
                    next += interval;
                    std::this_thread::sleep_until(next);
                    if (!state->running)
                        break;

                    {
                        CaptureState::Frame pending{nullptr};
                        {
                            std::lock_guard<std::mutex> lock(state->frameMutex);
                            std::swap(pending, state->pending);
                        }
                        if (pending)
                            state->copyFrame(pending);
                    }
                    if (frame.empty())
                        continue;
                    if (!writeAll(state->pipe, frame.data(), frame.size())) {
                        state->fail(lastErrorText("WriteFile"));
                        break;
                    }
                    int repeats = 0;
                    while (state->running && repeats < fps
                           && std::chrono::steady_clock::now() >= next + interval) {
                        next += interval;
                        ++repeats;
                        if (!writeAll(state->pipe, frame.data(), frame.size())) {
                            state->fail(lastErrorText("WriteFile"));
                            failed = true;
                            break;
                        }
                    }
                    if (std::chrono::steady_clock::now() > next + interval * 2)
                        next = std::chrono::steady_clock::now();
                }
            }

            framePool.FrameArrived(token);
            session.Close();
            framePool.Close();
        } catch (const winrt::hresult_error& failure) {
            impl->signalInit(false, winrtText("starting window capture", failure));
        } catch (...) {
            impl->signalInit(false, QStringLiteral("starting window capture failed"));
        }

        if (state->pipe != INVALID_HANDLE_VALUE) {
            CloseHandle(state->pipe);
            state->pipe = INVALID_HANDLE_VALUE;
        }
    });

    return true;
}

bool WindowCaptureSource::matches(quintptr windowId, const QSize& size, int fps) const
{
    return isPrepared() && d->windowId == windowId && d->size == size && d->fps == fps;
}

bool WindowCaptureSource::start(QString* error)
{
    if (!isPrepared()) {
        if (error)
            *error = QStringLiteral("the window capture source is not prepared");
        return false;
    }
    QString failure;
    {
        std::unique_lock<std::mutex> lock(d->initMutex);
        d->startRequested = true;
        d->initChanged.notify_all();
        if (!d->initChanged.wait_for(lock, std::chrono::seconds(5), [this] { return d->initDone; }))
            failure = QStringLiteral("window capture did not initialize");
        else if (!d->initOk)
            failure = d->initError;
    }
    if (!failure.isEmpty()) {
        if (error)
            *error = failure;
        stop();
        return false;
    }
    return true;
}

void WindowCaptureSource::stop()
{
    if (d->state) {
        std::lock_guard<std::mutex> lock(d->initMutex);
        d->state->running = false;
        d->initChanged.notify_all();
    }
    if (d->thread.joinable()) {
        // Let an in-flight frame finish. If the reader stalls, cancel the
        // synchronous pipe operation, including one entered just after stop.
        const HANDLE worker = d->thread.native_handle();
        while (WaitForSingleObject(worker, 40) == WAIT_TIMEOUT)
            CancelSynchronousIo(worker);
        d->thread.join();
    }
    d->pipe = INVALID_HANDLE_VALUE;
    d->state.reset();
}

bool WindowCaptureSource::isPrepared() const
{
    return d->pipe != INVALID_HANDLE_VALUE;
}

bool WindowCaptureSource::requiresSystemBorder() const
{
    return d->systemBorder;
}

QString WindowCaptureSource::pipePath() const
{
    return d->pipePath;
}

QSize WindowCaptureSource::size() const
{
    return d->size;
}

QString WindowCaptureSource::lastError() const
{
    if (!d->state)
        return {};
    std::lock_guard<std::mutex> lock(d->state->errorMutex);
    return d->state->error;
}

} // namespace Platform
