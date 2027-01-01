#include "CaptureOverlay.h"
#include "CaptureMenuResult.h"
#include "CaptureModeToolbar.h"
#include "CaptureCountdownPill.h"
#include "MonitorPicker.h"
#include "RecordingControlsWindow.h"
#include "ScreenCapture.h"
#include "Sandbox.h"
#include "platform/recording.h"
#include "platform/windows/recording_controls.h"
#include "platform/windows/scroll_controls.h"
#include "platform/x11/scroll_capture_x11.h"

#include <QApplication>
#include <QCursor>
#include <QDateTime>
#include <QFile>
#include <QIcon>
#include <QPixmap>
#include <QPointer>
#include <QSize>
#include <QScreen>
#include <QTimer>
#include <QDBusConnection>
#include <QDBusInterface>
#include <QDBusMessage>
#include <QDBusReply>
#include <QTemporaryFile>
#include <QFileInfo>
#include <QDir>
#include <QElapsedTimer>
#include <QLocalServer>
#include <QLocalSocket>
#include <QStandardPaths>
#include <QUrl>
#include <QEventLoop>
#include <QThread>
#include <memory>
#include <vector>

#include <QCoreApplication>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QJsonParseError>

#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

#if defined(Q_OS_UNIX)
#include <unistd.h>
#include <fcntl.h>
#endif

namespace {

constexpr int kExitRecordConfigUpdated = 6;
constexpr int kExitRegionUnavailable = 7;
constexpr int kExitForwardedToExistingOverlay = 10;
constexpr char kOverlayFocusRequest[] = "focus";
constexpr char kOverlayCancelRequest[] = "cancel";

QString overlaySocketPath()
{
    return QDir(runtimeIpcDirectory())
      .filePath(QStringLiteral("apexshot-capture-overlay.sock"));
}

bool forwardOverlayRequestToExistingOverlay(const QString& socketPath, const char* request)
{
    QLocalSocket socket;
    socket.connectToServer(socketPath);
    if (!socket.waitForConnected(150)) {
        return false;
    }

    socket.write(request);
    socket.write("\n");
    socket.flush();
    socket.waitForBytesWritten(150);
    socket.disconnectFromServer();
    return true;
}

template <typename FocusFn, typename CancelFn>
void handleOverlayControlPayload(const QByteArray& payload, FocusFn&& focusFn, CancelFn&& cancelFn)
{
    if (payload == kOverlayFocusRequest) {
        focusFn();
    } else if (payload == kOverlayCancelRequest) {
        cancelFn();
    }
}

QByteArray jsonEscape(const QString& value)
{
    const auto utf8 = value.toUtf8();
    QByteArray escaped;
    escaped.reserve(utf8.size() + 8);

    for (const char c : utf8) {
        switch (c) {
        case '"':
            escaped += "\\\"";
            break;
        case '\\':
            escaped += "\\\\";
            break;
        case '\n':
            escaped += "\\n";
            break;
        case '\r':
            escaped += "\\r";
            break;
        case '\t':
            escaped += "\\t";
            break;
        default:
            escaped += c;
            break;
        }
    }
    return escaped;
}

void printCaptureScreenJson(const QString& path,
                            const QSize& size,
                            const char* mode = nullptr,
                            const QRect& targetDisplay = QRect(),
                            const QRect& selectedArea = QRect())
{
    const auto escapedPath = jsonEscape(path);
    QByteArray fields;
    if (mode && *mode) {
        fields += ",\"mode\":\"";
        fields += mode;
        fields += '"';
    }
    if (targetDisplay.isValid()) {
        fields += QStringLiteral(",\"screen_x\":%1,\"screen_y\":%2,"
                                 "\"screen_width\":%3,\"screen_height\":%4")
                      .arg(targetDisplay.x())
                      .arg(targetDisplay.y())
                      .arg(targetDisplay.width())
                      .arg(targetDisplay.height())
                      .toUtf8();
    }
    // What "Capture Previous Area" repeats, in desktop coordinates.
    if (selectedArea.isValid()) {
        fields += QStringLiteral(",\"area_x\":%1,\"area_y\":%2,"
                                 "\"area_width\":%3,\"area_height\":%4")
                      .arg(selectedArea.x())
                      .arg(selectedArea.y())
                      .arg(selectedArea.width())
                      .arg(selectedArea.height())
                      .toUtf8();
    }
    std::printf("{\"path\":\"%s\",\"width\":%d,\"height\":%d%s}\n",
                escapedPath.constData(),
                size.width(),
                size.height(),
                fields.constData());
    std::fflush(stdout);
}

QString persistCaptureForStandaloneTest(const QString& sourcePath, bool enabled)
{
    if (!enabled || sourcePath.isEmpty()) {
        return sourcePath;
    }

    QString picturesDir = QStandardPaths::writableLocation(QStandardPaths::PicturesLocation);
    if (picturesDir.isEmpty()) {
        picturesDir = QDir::home().filePath(QStringLiteral("Pictures"));
    }
    const QString outputDir = QDir(picturesDir).filePath(QStringLiteral("ApexShot"));
    if (!QDir().mkpath(outputDir)) {
        std::fprintf(stderr,
                     "apexshot-capture: failed to create output directory %s\n",
                     outputDir.toLocal8Bit().constData());
        return sourcePath;
    }

    const QString filename = QStringLiteral("ApexShot-%1-%2.png")
        .arg(QDateTime::currentDateTime().toString(QStringLiteral("yyyyMMdd-HHmmss-zzz")))
        .arg(QCoreApplication::applicationPid());
    const QString destination = QDir(outputDir).filePath(filename);
    if (!QFile::copy(sourcePath, destination)) {
        std::fprintf(stderr,
                     "apexshot-capture: failed to save standalone capture to %s\n",
                     destination.toLocal8Bit().constData());
        return sourcePath;
    }

    std::fprintf(stderr,
                 "apexshot-capture: saved standalone capture to %s\n",
                 destination.toLocal8Bit().constData());
    return destination;
}

/// JSON-escape one string, quotes included, so a device description with a
/// quote or backslash cannot break the recording request.
QByteArray jsonString(const QString& text)
{
    QByteArray out;
    out.reserve(text.size() + 2);
    out += '"';
    for (const QChar character : text) {
        switch (character.unicode()) {
        case '"':
            out += "\\\"";
            break;
        case '\\':
            out += "\\\\";
            break;
        case '\n':
            out += "\\n";
            break;
        case '\r':
            out += "\\r";
            break;
        case '\t':
            out += "\\t";
            break;
        default:
            if (character.unicode() < 0x20) {
                out += QByteArray("\\u")
                           + QByteArray::number(character.unicode(), 16)
                                 .rightJustified(4, '0');
            } else {
                out += QString(character).toUtf8();
            }
            break;
        }
    }
    out += '"';
    return out;
}

void printRecordingJson(const QRect& sel, const char* mode, const char* recordType,
                         bool controls, bool mic, bool speaker,
                         const QString& micDevice, const QString& speakerApp,
                         quint32 speakerAppPid,
                         bool clicks, bool keystrokes,
                         double clickSize, int clickColor, int clickStyle,
                         bool clickAnimate, double keySize, int keyPosition,
                         int keyAppearance, bool keyBlurBg, int keyFilter,
                         bool displayRecTime, bool hidpi, bool doNotDisturb,
                         bool showCursor, bool rememberSelection,
                         bool dimScreen, bool countdown,
                         int videoFormat, int videoMaxRes, int videoFps, bool recordMono, bool openEditor,
                         bool fullscreen, bool window = false)
{
    const QByteArray micDeviceJson = jsonString(micDevice);
    const QByteArray speakerAppJson = jsonString(speakerApp);
    std::printf("{\"x\":%d,\"y\":%d,\"width\":%d,\"height\":%d,"
                "\"mode\":\"%s\",\"record_type\":\"%s\","
                "\"controls\":%s,\"mic\":%s,\"speaker\":%s,"
                "\"mic_device\":%s,\"speaker_app\":%s,\"speaker_app_pid\":%u,"
                "\"clicks\":%s,\"keystrokes\":%s,"
                "\"click_size\":%.4f,\"click_color\":%d,"
                "\"click_style\":%d,\"click_animate\":%s,"
                "\"key_size\":%.4f,\"key_position\":%d,\"key_appearance\":%d,"
                "\"key_blur_bg\":%s,\"key_filter\":%d,"
                "\"display_rec_time\":%s,\"hidpi\":%s,"
                "\"notifications\":%s,\"cursor\":%s,"
                "\"remember_selection\":%s,\"dim_screen\":%s,"
                "\"countdown\":%s,"
                "\"video_format\":%d,\"video_max_res\":%d,\"video_fps\":%d,"
                "\"record_mono\":%s,\"open_editor\":%s,\"fullscreen\":%s,\"window\":%s}\n",
                sel.x(), sel.y(), sel.width(), sel.height(),
                mode,
                recordType,
                controls ? "true" : "false",
                mic ? "true" : "false",
                speaker ? "true" : "false",
                micDeviceJson.constData(),
                speakerAppJson.constData(),
                static_cast<unsigned>(speakerAppPid),
                clicks ? "true" : "false",
                keystrokes ? "true" : "false",
                clickSize,
                clickColor,
                clickStyle,
                clickAnimate ? "true" : "false",
                keySize,
                keyPosition,
                keyAppearance,
                keyBlurBg ? "true" : "false",
                keyFilter,
                displayRecTime ? "true" : "false",
                hidpi ? "true" : "false",
                doNotDisturb ? "true" : "false",
                showCursor ? "true" : "false",
                rememberSelection ? "true" : "false",
                dimScreen ? "true" : "false",
                countdown ? "true" : "false",
                0,
                videoMaxRes,
                videoFps,
                recordMono ? "true" : "false",
                openEditor ? "true" : "false",
                fullscreen ? "true" : "false",
                window ? "true" : "false");
    std::fflush(stdout);
}

int exitCodeForStatus(ScreenCapture::CaptureStatus status)
{
    return status == ScreenCapture::CaptureStatus::Cancelled ? 1 : 2;
}

void waitForOverlayUnmap()
{
    QApplication::sendPostedEvents();
    QApplication::processEvents(QEventLoop::AllEvents, 50);
    if (qEnvironmentVariableIsSet("WAYLAND_DISPLAY")) {
        QThread::msleep(300);
        QApplication::processEvents(QEventLoop::AllEvents, 50);
    }
}

/// Drive one scrolling capture to completion and print the stitched PNG the
/// same way the other area paths report their image.
int runX11ScrollCapture(const QRect& region, quintptr windowId)
{
    Platform::ScrollCaptureSession session;
    QImage result;
    QString error;
    bool sessionFinished = false;
    bool succeeded = false;

    QObject::connect(&session,
                     &Platform::ScrollCaptureSession::finished,
                     [&](bool ok, const QImage& image, const QString& message) {
                         sessionFinished = true;
                         succeeded = ok;
                         result = image;
                         error = message;
                     });

    QEventLoop loop;
    QObject::connect(&session,
                     &Platform::ScrollCaptureSession::finished,
                     &loop,
                     &QEventLoop::quit);

    QString startError;
    if (!session.start(region, windowId, startError)) {
        std::fprintf(stderr,
                     "apexshot-capture: scroll capture failed: %s\n",
                     startError.toLocal8Bit().constData());
        return 2;
    }

    if (!sessionFinished) {
        auto* controls = new ScrollControls(&session, region);
        controls->show();
        controls->raise();
    }

    if (!sessionFinished)
        loop.exec();

    if (!succeeded) {
        if (error.isEmpty()) {
            std::fprintf(stderr, "apexshot-capture: scroll capture cancelled\n");
            return 1;
        }
        std::fprintf(stderr,
                     "apexshot-capture: scroll capture failed: %s\n",
                     error.toLocal8Bit().constData());
        return 2;
    }

    QString imagePath;
    QSize imageSize;
    QString saveError;
    if (!ScreenCapture::saveImageToTempPng(result, imagePath, imageSize, saveError)) {
        std::fprintf(stderr,
                     "apexshot-capture: scroll capture failed: %s\n",
                     saveError.toLocal8Bit().constData());
        return 2;
    }
    printCaptureScreenJson(imagePath, imageSize, "scroll");
    return 0;
}

} // namespace

// ── Warm worker (file scope) ────────────────────────────────────────────────

static QString workerSocketPath()
{
    return QDir(runtimeIpcDirectory())
      .filePath(QStringLiteral("apexshot-capture-worker.sock"));
}

int runCaptureJob(QApplication& app, int argc, char* argv[]);

/// Run a capture job while capturing stdout/stderr to byte arrays (Unix).
static int runCaptureJobCaptured(QApplication& app,
                                 int argc,
                                 char* argv[],
                                 QByteArray& outStdout,
                                 QByteArray& outStderr)
{
#if defined(Q_OS_UNIX)
    fflush(stdout);
    fflush(stderr);

    QTemporaryFile outFile;
    QTemporaryFile errFile;
    outFile.setAutoRemove(true);
    errFile.setAutoRemove(true);
    if (!outFile.open() || !errFile.open()) {
        return runCaptureJob(app, argc, argv);
    }

    const int outFd = outFile.handle();
    const int errFd = errFile.handle();
    if (outFd < 0 || errFd < 0) {
        return runCaptureJob(app, argc, argv);
    }

    const int savedOut = dup(STDOUT_FILENO);
    const int savedErr = dup(STDERR_FILENO);
    if (savedOut < 0 || savedErr < 0) {
        if (savedOut >= 0)
            close(savedOut);
        if (savedErr >= 0)
            close(savedErr);
        return runCaptureJob(app, argc, argv);
    }

    dup2(outFd, STDOUT_FILENO);
    dup2(errFd, STDERR_FILENO);

    const int code = runCaptureJob(app, argc, argv);

    fflush(stdout);
    fflush(stderr);
    dup2(savedOut, STDOUT_FILENO);
    dup2(savedErr, STDERR_FILENO);
    close(savedOut);
    close(savedErr);

    outFile.seek(0);
    errFile.seek(0);
    outStdout = outFile.readAll();
    outStderr = errFile.readAll();

    // Mirror job stderr to the real worker stderr for journalctl.
    if (!outStderr.isEmpty()) {
        fwrite(outStderr.constData(), 1, static_cast<size_t>(outStderr.size()), stderr);
        fflush(stderr);
    }
    return code;
#else
    Q_UNUSED(outStdout);
    Q_UNUSED(outStderr);
    return runCaptureJob(app, argc, argv);
#endif
}

static QByteArray readSocketLine(QLocalSocket& socket, int timeoutMs)
{
    QElapsedTimer timer;
    timer.start();
    QByteArray buffer;
    while (timer.elapsed() < timeoutMs) {
        if (socket.state() != QLocalSocket::ConnectedState) {
            break;
        }
        while (socket.bytesAvailable() > 0) {
            const QByteArray chunk = socket.read(1);
            if (chunk.isEmpty()) {
                break;
            }
            const char ch = chunk.at(0);
            if (ch == '\n') {
                return buffer;
            }
            buffer.append(ch);
            if (buffer.size() > 1024 * 1024) {
                return buffer;
            }
        }
        if (!socket.waitForReadyRead(
              qMin(200, timeoutMs - static_cast<int>(timer.elapsed())))) {
            if (socket.state() != QLocalSocket::ConnectedState) {
                break;
            }
        }
    }
    return buffer;
}

static int runWorkerServer(QApplication& app)
{
    const QString sockPath = workerSocketPath();
    if (!QDir().mkpath(QFileInfo(sockPath).absolutePath())) {
        std::fprintf(stderr,
                     "apexshot-capture: worker failed to create socket directory for %s\n",
                     sockPath.toLocal8Bit().constData());
        return 2;
    }
    QLocalServer::removeServer(sockPath);

    QLocalServer server;
    server.setSocketOptions(QLocalServer::UserAccessOption);
    if (!server.listen(sockPath)) {
        std::fprintf(stderr,
                     "apexshot-capture: worker failed to listen on %s: %s\n",
                     sockPath.toLocal8Bit().constData(),
                     server.errorString().toLocal8Bit().constData());
        return 2;
    }

    std::fprintf(stderr,
                 "apexshot-capture: worker ready (pid=%lld) on %s\n",
                 static_cast<long long>(QCoreApplication::applicationPid()),
                 sockPath.toLocal8Bit().constData());

    bool running = true;
    while (running) {
        // Pump Qt + wait for the next client without busy-spinning.
        if (!server.waitForNewConnection(500)) {
            QCoreApplication::processEvents(QEventLoop::AllEvents, 50);
            continue;
        }

        while (QLocalSocket* client = server.nextPendingConnection()) {
            client->setReadBufferSize(2 * 1024 * 1024);
            if (client->state() != QLocalSocket::ConnectedState) {
                client->deleteLater();
                continue;
            }

            // Request line is small and arrives immediately.
            const QByteArray requestLine = readSocketLine(*client, 10000);
            if (requestLine.isEmpty()) {
                client->disconnectFromServer();
                client->deleteLater();
                continue;
            }

            QJsonParseError parseError;
            const QJsonDocument doc = QJsonDocument::fromJson(requestLine, &parseError);
            if (parseError.error != QJsonParseError::NoError || !doc.isObject()) {
                const QByteArray err = QByteArray(
                  "{\"exit_code\":2,\"stdout\":\"\",\"stderr\":\"invalid worker request json\"}");
                client->write(err);
                client->write("\n");
                client->flush();
                client->disconnectFromServer();
                client->deleteLater();
                continue;
            }

            const QJsonObject obj = doc.object();
            const QString cmd = obj.value(QStringLiteral("cmd")).toString();

            if (cmd == QLatin1String("ping")) {
                QJsonObject pong;
                pong.insert(QStringLiteral("ok"), true);
                pong.insert(QStringLiteral("pid"),
                            static_cast<qint64>(QCoreApplication::applicationPid()));
                const QByteArray payload =
                  QJsonDocument(pong).toJson(QJsonDocument::Compact);
                client->write(payload);
                client->write("\n");
                client->flush();
                client->disconnectFromServer();
                client->deleteLater();
                continue;
            }

            if (cmd == QLatin1String("shutdown")) {
                QJsonObject bye;
                bye.insert(QStringLiteral("ok"), true);
                const QByteArray payload =
                  QJsonDocument(bye).toJson(QJsonDocument::Compact);
                client->write(payload);
                client->write("\n");
                client->flush();
                if (client->state() == QLocalSocket::ConnectedState) {
                    client->waitForBytesWritten(500);
                }
                client->disconnectFromServer();
                client->deleteLater();
                running = false;
                break;
            }

            // Default: run a capture job with the provided argv list.
            const QJsonArray argsJson = obj.value(QStringLiteral("args")).toArray();
            const QString background = obj.value(QStringLiteral("background")).toString();

            std::vector<QByteArray> storage;
            storage.reserve(static_cast<size_t>(argsJson.size()) + 4);
            storage.emplace_back(QByteArray("apexshot-capture"));
            for (const QJsonValue& v : argsJson) {
                storage.emplace_back(v.toString().toUtf8());
            }
            if (!background.isEmpty()) {
                storage.emplace_back(QByteArray("--background"));
                storage.emplace_back(background.toUtf8());
            }

            std::vector<char*> argvPtrs;
            argvPtrs.reserve(storage.size());
            for (QByteArray& s : storage) {
                argvPtrs.push_back(s.data());
            }

            QByteArray jobStdout;
            QByteArray jobStderr;
            const int exitCode = runCaptureJobCaptured(app,
                                                       static_cast<int>(argvPtrs.size()),
                                                       argvPtrs.data(),
                                                       jobStdout,
                                                       jobStderr);

            // Drain residual events so the next job's app.exec() starts clean.
            QCoreApplication::processEvents(QEventLoop::AllEvents, 50);

            QJsonObject response;
            response.insert(QStringLiteral("exit_code"), exitCode);
            response.insert(QStringLiteral("stdout"), QString::fromUtf8(jobStdout));
            response.insert(QStringLiteral("stderr"), QString::fromUtf8(jobStderr));
            const QByteArray payload =
              QJsonDocument(response).toJson(QJsonDocument::Compact);
            client->write(payload);
            client->write("\n");
            client->flush();
            if (client->state() == QLocalSocket::ConnectedState) {
                client->waitForBytesWritten(2000);
            }
            client->disconnectFromServer();
            client->deleteLater();
            QCoreApplication::processEvents(QEventLoop::AllEvents, 50);
        }
    }

    server.close();
    QLocalServer::removeServer(sockPath);
    std::fprintf(stderr, "apexshot-capture: worker shutting down\n");
    return 0;
}

/// Host the shared recording bar for an X11 recording whose recorder lives in
/// the Rust process. User commands leave on stdout and the recorder's pause or
/// resume comes back on stdin, so the bar looks and behaves as it does when
/// the recorder runs in this process.
int runRecordingControlsMode(QApplication& app, const QByteArray& paramsJson)
{
    QJsonObject params;
    const QJsonDocument document = QJsonDocument::fromJson(paramsJson);
    if (document.isObject())
        params = document.object();

    const auto intValue = [&params](const char* key) {
        return params.value(QString::fromLatin1(key)).toInt();
    };

    QRect captureRegion(intValue("capture_x"),
                        intValue("capture_y"),
                        intValue("capture_w"),
                        intValue("capture_h"));
    const bool fullscreen = params.value(QStringLiteral("is_fullscreen")).toBool();
    // The shared bar always draws its timer, as it does on the other platform.
    const bool showTimer = params.value(QStringLiteral("show_timer")).toBool(true);
    Q_UNUSED(showTimer);
    if (fullscreen || captureRegion.width() <= 0 || captureRegion.height() <= 0) {
        QScreen* screen = QGuiApplication::screenAt(captureRegion.center());
        if (!screen)
            screen = QGuiApplication::primaryScreen();
        if (screen) {
            // The bar positions itself in device pixels; a full display is the
            // screen's geometry at its device pixel ratio.
            const QRect geometry = screen->geometry();
            const qreal dpr = screen->devicePixelRatio();
            captureRegion = QRect(qRound(geometry.x() * dpr),
                                  qRound(geometry.y() * dpr),
                                  qRound(geometry.width() * dpr),
                                  qRound(geometry.height() * dpr));
        }
    }

    Platform::RecordingSession session;
    QPointer<RecordingControls> controls =
        new RecordingControls(&session, captureRegion);
    QObject::connect(controls.data(), &RecordingControls::restartRequested, [] {
        std::fputs("restart\n", stdout);
        std::fflush(stdout);
    });
    QObject::connect(&session,
                     &Platform::RecordingSession::finished,
                     &app,
                     &QCoreApplication::quit,
                     Qt::QueuedConnection);

    controls->show();
    // The recorder masks the bar out of the video by window id, so report the
    // top-level window once it exists.
    QTimer::singleShot(0, &app, [controls] {
        if (!controls)
            return;
        std::printf("xid %llu\n", static_cast<unsigned long long>(controls->winId()));
        std::fflush(stdout);
    });

    const int code = app.exec();
    delete controls.data();
    return code;
}

int main(int argc, char* argv[])
{
    if (isFlatpakSandboxed()) {
        if (qEnvironmentVariableIsEmpty("QT_QPA_PLATFORM")
            && !qEnvironmentVariableIsEmpty("WAYLAND_DISPLAY")) {
            qputenv("QT_QPA_PLATFORM", "wayland");
        }
    } else {
        qputenv("QT_QPA_PLATFORM", "");
    }
    qputenv("QT_IM_MODULE", "compose");

    bool workerMode = false;
    bool recordingControlsMode = false;
    QByteArray recordingControlsParams;
    for (int i = 1; i < argc; ++i) {
        if (std::strcmp(argv[i], "--worker") == 0) {
            workerMode = true;
        } else if (std::strcmp(argv[i], "--recording-controls") == 0 && i + 1 < argc) {
            recordingControlsMode = true;
            recordingControlsParams = QByteArray(argv[i + 1]);
            ++i;
        }
    }

    QApplication app(argc, argv);
    // Match the Rust overlay/editor typography. Qt falls back to the system
    // sans when the Inter family is unavailable.
    {
        QFont overlayFont = app.font();
        overlayFont.setFamily(QStringLiteral("DM Sans"));
        // Pin the base size too: Qt otherwise leaves it at the desktop's
        // preferred point size, so dialogs and popups inherit whatever the
        // system picks. Widgets that set their own pixel size are unaffected.
        // Windows keeps its system size, which its own dialogs are laid out for.
#if !defined(Q_OS_WIN)
        overlayFont.setPixelSize(14);
#endif
        app.setFont(overlayFont);
    }
    app.setApplicationName("ApexShot Capture");
    const QString desktopFileName = isFlatpakSandboxed()
        ? QStringLiteral("org.apexshot.ApexShot")
        : QStringLiteral("io.github.codegoddy.apexshot");
    app.setDesktopFileName(desktopFileName);
    app.setWindowIcon(QIcon::fromTheme(desktopFileName));

    // The controls bar is a small standalone window: it must not open the
    // overlay, the worker socket, or ask for the session bus.
    if (recordingControlsMode)
        return runRecordingControlsMode(app, recordingControlsParams);

    if (!QDBusConnection::sessionBus().isConnected()) {
        std::fprintf(stderr, "apexshot-capture: session bus not connected: %s\n",
            QDBusConnection::sessionBus().lastError().message().toLocal8Bit().constData());
    }

    if (workerMode) {
        return runWorkerServer(app);
    }

    return runCaptureJob(app, argc, argv);
}

int runCaptureJob(QApplication& app, int argc, char* argv[])
{
    bool captureScreenMode = false;
    bool areaInitMode = false;
    bool crosshairCaptureMode = false;
    bool windowCaptureMode = false;
    bool captureMenuMode = false;
    bool captureMenuResultSpecified = false;
    bool malformedCaptureMenuResultArgument = false;
    QByteArray captureMenuResultJson;
    CaptureMenuResult::Selection selectedCaptureMenuResult;
    bool saveOutput = false;
    bool recordControlsMode = false;
    bool timerCaptureEnabled = false;
    QString backgroundPath;
    QString controlDbusDest;
    QString controlSessionId;
    int controlCaptureX = 0;
    int controlCaptureY = 0;
    int controlCaptureW = 0;
    int controlCaptureH = 0;
    bool controlFullscreen = false;
    bool controlShowTimer = true;
    QRect restoreSel;
    QRect captureRegion;
    bool initialMic = false;
    QString initialMicDevice;
    bool initialSpeaker = false;
    // Linux: the app the last recording captured, and whether this session
    // can capture one app at all.
    QString initialSpeakerApp;
    quint32 initialSpeakerAppPid = 0;
    bool initialAppAudio = false;
    bool initialRecControls = true;
    bool initialDisplayRecTime = false;
    bool initialHidpi = true;
    bool initialDoNotDisturb = true;
    bool initialShowCursor = true;
    bool initialRecClicks = false;
    bool initialRecKeystrokes = false;
    double initialClickSize = 0.3;
    int initialClickColor = 0;
    int initialClickStyle = 0;
    bool initialClickAnimate = true;
    double initialKeySize = 0.32;
    int initialKeyPosition = 0;
    int initialKeyAppearance = 0;
    bool initialKeyBlurBg = true;
    int initialKeyFilter = 0;
    bool initialRememberSelection = false;
    bool initialDimScreen = true;
    bool initialShowCountdown = true;
    int initialCaptureDelaySeconds = 5;
    int screenshotTimerSeconds = 0;
    bool screenshotCursor = false;
    QString selectionCursor = QStringLiteral("Disabled");
    bool showZoomPreview = false;
    bool freezeSelectionBackground = true;
    int initialVideoFormat = 0;
    int initialVideoMaxRes = 0;
    int initialVideoFps = 2;
    bool initialRecordMono = false;
    bool initialOpenEditor = true;
    bool openRecordingUiMode = false;
    const QString sessionSocketPath = overlaySocketPath();
    QLocalServer sessionServer;
    ScreenCapture::CaptureSession captureSession;
    const QString captureMenuResultPrefix = QStringLiteral("--capture-menu-result=");

    for (int i = 1; i < argc; ++i) {
        if (std::strcmp(argv[i], "--background") == 0 && i + 1 < argc) {
            backgroundPath = QString::fromLocal8Bit(argv[i + 1]);
            ++i;
        } else if (std::strcmp(argv[i], "--capture-screen") == 0) {
            captureScreenMode = true;
        } else if (std::strcmp(argv[i], "--area-init") == 0) {
            areaInitMode = true;
        } else if (std::strcmp(argv[i], "--crosshair-capture") == 0) {
            crosshairCaptureMode = true;
        } else if (std::strcmp(argv[i], "--open-recording-ui") == 0) {
            openRecordingUiMode = true;
        } else if (std::strcmp(argv[i], "--window-capture") == 0) {
            windowCaptureMode = true;
        } else if (std::strcmp(argv[i], "--capture-menu") == 0) {
            captureMenuMode = true;
        } else if (QString::fromLocal8Bit(argv[i]).startsWith(
                     QStringLiteral("--capture-menu-result"))) {
            const QString argument = QString::fromLocal8Bit(argv[i]);
            if (captureMenuResultSpecified || !argument.startsWith(captureMenuResultPrefix)) {
                malformedCaptureMenuResultArgument = true;
            } else {
                captureMenuResultSpecified = true;
                captureMenuResultJson = argument.mid(captureMenuResultPrefix.size()).toUtf8();
            }
        } else if (std::strcmp(argv[i], "--save-output") == 0) {
            saveOutput = true;
        } else if (std::strcmp(argv[i], "--record-controls") == 0) {
            recordControlsMode = true;
        } else if (QString(argv[i]).startsWith("--dbus-dest=")) {
            controlDbusDest = QString(argv[i]).mid(12);
        } else if (QString(argv[i]).startsWith("--session-id=")) {
            controlSessionId = QString(argv[i]).mid(13);
        } else if (QString(argv[i]).startsWith("--capture-x=")) {
            controlCaptureX = QString(argv[i]).mid(12).toInt();
        } else if (QString(argv[i]).startsWith("--capture-y=")) {
            controlCaptureY = QString(argv[i]).mid(12).toInt();
        } else if (QString(argv[i]).startsWith("--capture-w=")) {
            controlCaptureW = QString(argv[i]).mid(12).toInt();
        } else if (QString(argv[i]).startsWith("--capture-h=")) {
            controlCaptureH = QString(argv[i]).mid(12).toInt();
        } else if (std::strcmp(argv[i], "--fullscreen") == 0) {
            controlFullscreen = true;
        } else if (std::strcmp(argv[i], "--show-timer") == 0) {
            controlShowTimer = true;
        } else if (std::strcmp(argv[i], "--hide-timer") == 0) {
            controlShowTimer = false;
        } else if (QString(argv[i]).startsWith("--timer-seconds=")) {
            screenshotTimerSeconds = std::max(0, QString(argv[i]).mid(16).toInt());
            initialCaptureDelaySeconds = screenshotTimerSeconds;
        } else if (QString(argv[i]).startsWith("--screenshot-cursor=")) {
            screenshotCursor = QString(argv[i]).mid(20) == QStringLiteral("1");
        } else if (QString(argv[i]).startsWith("--restore-selection=")) {
            // Format: --restore-selection=x,y,w,h
            QString val = QString(argv[i]).mid(20);
            QStringList parts = val.split(',');
            if (parts.size() == 4) {
                restoreSel = QRect(parts[0].toInt(), parts[1].toInt(),
                                   parts[2].toInt(), parts[3].toInt());
            }
        } else if (QString(argv[i]).startsWith("--capture-region=")) {
            // Format: --capture-region=x,y,w,h
            const QStringList parts = QString(argv[i]).mid(17).split(',');
            if (parts.size() == 4) {
                captureRegion = QRect(parts[0].toInt(), parts[1].toInt(),
                                      parts[2].toInt(), parts[3].toInt());
            }
        } else if (QString(argv[i]).startsWith("--selection-cursor=")) {
            selectionCursor = QString(argv[i]).mid(19);
        } else if (QString(argv[i]).startsWith("--show-zoom-preview=")) {
            showZoomPreview = QString(argv[i]).mid(20) == QStringLiteral("1");
        } else if (QString(argv[i]).startsWith("--freeze-selection-bg=")) {
            freezeSelectionBackground = QString(argv[i]).mid(22) == QStringLiteral("1");
        } else if (std::strcmp(argv[i], "--rec-mic") == 0) {
            initialMic = true;
        } else if (QString(argv[i]).startsWith("--rec-mic-device=")) {
            initialMicDevice = QString(argv[i]).mid(17);
        } else if (std::strcmp(argv[i], "--rec-speaker") == 0) {
            initialSpeaker = true;
        } else if (QString(argv[i]).startsWith("--rec-speaker-app-pid=")) {
            initialSpeakerAppPid = QString(argv[i]).mid(22).toUInt();
        } else if (QString(argv[i]).startsWith("--rec-speaker-app=")) {
            initialSpeakerApp = QString(argv[i]).mid(18);
        } else if (QString(argv[i]).startsWith("--rec-app-audio=")) {
            initialAppAudio = QString(argv[i]).mid(16) == QStringLiteral("1");
        } else if (std::strcmp(argv[i], "--rec-controls") == 0) {
            initialRecControls = true;
        } else if (std::strcmp(argv[i], "--no-rec-controls") == 0) {
            initialRecControls = false;
        } else if (std::strcmp(argv[i], "--display-rec-time") == 0) {
            initialDisplayRecTime = true;
        } else if (std::strcmp(argv[i], "--no-display-rec-time") == 0) {
            initialDisplayRecTime = false;
        } else if (std::strcmp(argv[i], "--hidpi") == 0) {
            initialHidpi = true;
        } else if (std::strcmp(argv[i], "--no-hidpi") == 0) {
            initialHidpi = false;
        } else if (std::strcmp(argv[i], "--do-not-disturb") == 0) {
            initialDoNotDisturb = true;
        } else if (std::strcmp(argv[i], "--no-do-not-disturb") == 0) {
            initialDoNotDisturb = false;
        } else if (std::strcmp(argv[i], "--show-cursor") == 0) {
            initialShowCursor = true;
        } else if (std::strcmp(argv[i], "--no-show-cursor") == 0) {
            initialShowCursor = false;
        } else if (std::strcmp(argv[i], "--rec-clicks") == 0) {
            initialRecClicks = true;
        } else if (std::strcmp(argv[i], "--no-rec-clicks") == 0) {
            initialRecClicks = false;
        } else if (std::strcmp(argv[i], "--rec-keystrokes") == 0) {
            initialRecKeystrokes = true;
        } else if (std::strcmp(argv[i], "--no-rec-keystrokes") == 0) {
            initialRecKeystrokes = false;
        } else if (QString(argv[i]).startsWith("--rec-click-size=")) {
            bool ok = false;
            double v = QString(argv[i]).mid(17).toDouble(&ok);
            if (ok) initialClickSize = std::clamp(v, 0.0, 1.0);
        } else if (QString(argv[i]).startsWith("--rec-click-color=")) {
            bool ok = false;
            int v = QString(argv[i]).mid(18).toInt(&ok);
            if (ok) initialClickColor = std::clamp(v, 0, 8);
        } else if (QString(argv[i]).startsWith("--rec-click-style=")) {
            bool ok = false;
            int v = QString(argv[i]).mid(18).toInt(&ok);
            if (ok) initialClickStyle = std::clamp(v, 0, 1);
        } else if (std::strcmp(argv[i], "--rec-click-animate") == 0) {
            initialClickAnimate = true;
        } else if (std::strcmp(argv[i], "--no-rec-click-animate") == 0) {
            initialClickAnimate = false;
        } else if (QString(argv[i]).startsWith("--rec-key-size=")) {
            bool ok = false;
            double v = QString(argv[i]).mid(15).toDouble(&ok);
            if (ok) initialKeySize = std::clamp(v, 0.0, 1.0);
        } else if (QString(argv[i]).startsWith("--rec-key-position=")) {
            bool ok = false;
            int v = QString(argv[i]).mid(19).toInt(&ok);
            if (ok) initialKeyPosition = std::clamp(v, 0, 5);
        } else if (QString(argv[i]).startsWith("--rec-key-appearance=")) {
            bool ok = false;
            int v = QString(argv[i]).mid(21).toInt(&ok);
            if (ok) initialKeyAppearance = std::clamp(v, 0, 1);
        } else if (std::strcmp(argv[i], "--rec-key-blur-bg") == 0) {
            initialKeyBlurBg = true;
        } else if (std::strcmp(argv[i], "--no-rec-key-blur-bg") == 0) {
            initialKeyBlurBg = false;
        } else if (QString(argv[i]).startsWith("--rec-key-filter=")) {
            bool ok = false;
            int v = QString(argv[i]).mid(17).toInt(&ok);
            if (ok) initialKeyFilter = std::clamp(v, 0, 1);
        } else if (std::strcmp(argv[i], "--remember-selection") == 0) {
            initialRememberSelection = true;
        } else if (std::strcmp(argv[i], "--no-remember-selection") == 0) {
            initialRememberSelection = false;
        } else if (std::strcmp(argv[i], "--dim-screen") == 0) {
            initialDimScreen = true;
        } else if (std::strcmp(argv[i], "--no-dim-screen") == 0) {
            initialDimScreen = false;
        } else if (std::strcmp(argv[i], "--show-countdown") == 0) {
            initialShowCountdown = true;
        } else if (std::strcmp(argv[i], "--no-show-countdown") == 0) {
            initialShowCountdown = false;
        } else if (QString(argv[i]).startsWith("--video-format=")) {
            bool ok = false;
            int v = QString(argv[i]).mid(15).toInt(&ok);
            if (ok && v >= 0 && v <= 1) initialVideoFormat = v;
        } else if (QString(argv[i]).startsWith("--video-max-res=")) {
            bool ok = false;
            int v = QString(argv[i]).mid(16).toInt(&ok);
            if (ok && v >= 0 && v <= 2) initialVideoMaxRes = v;
        } else if (QString(argv[i]).startsWith("--video-fps=")) {
            bool ok = false;
            int v = QString(argv[i]).mid(12).toInt(&ok);
            if (ok && v >= 0 && v <= 3) initialVideoFps = v;
        } else if (std::strcmp(argv[i], "--record-mono") == 0) {
            initialRecordMono = true;
        } else if (std::strcmp(argv[i], "--no-record-mono") == 0) {
            initialRecordMono = false;
        } else if (std::strcmp(argv[i], "--open-editor") == 0) {
            initialOpenEditor = true;
        } else if (std::strcmp(argv[i], "--no-open-editor") == 0) {
            initialOpenEditor = false;
        }
    }

    if ((captureScreenMode && areaInitMode) ||
        (captureScreenMode && crosshairCaptureMode) ||
        (areaInitMode && crosshairCaptureMode)) {
        std::fprintf(stderr,
                     "apexshot-capture: interactive capture modes are mutually exclusive\n");
        return 2;
    }

    if (malformedCaptureMenuResultArgument
        || (captureMenuResultSpecified
            && (!captureMenuMode || !areaInitMode || captureScreenMode || crosshairCaptureMode
                || windowCaptureMode || recordControlsMode || openRecordingUiMode))) {
        std::fprintf(stderr, "apexshot-capture: invalid Quick Capture menu argument\n");
        return 2;
    }
    if (captureMenuResultSpecified) {
        QString menuError;
        if (!CaptureMenuResult::parse(captureMenuResultJson,
                                      true,
                                      &selectedCaptureMenuResult,
                                      &menuError)) {
            std::fprintf(stderr,
                         "apexshot-capture: invalid Quick Capture menu state: %s\n",
                         menuError.toLocal8Bit().constData());
            return 2;
        }
    }

    // Every interactive overlay is scoped to one display. This includes the
    // legacy direct area selector used by recording as well as screenshot and
    // recording-UI entry points.
    const bool interactiveOverlayMode = !recordControlsMode;
    if (interactiveOverlayMode) {
        if (!captureMenuResultSpecified
            && forwardOverlayRequestToExistingOverlay(sessionSocketPath, kOverlayFocusRequest)) {
            return kExitForwardedToExistingOverlay;
        }

        if (!QDir().mkpath(QFileInfo(sessionSocketPath).absolutePath())) {
            std::fprintf(stderr,
                         "apexshot-capture: failed to create socket directory for %s\n",
                         sessionSocketPath.toLocal8Bit().constData());
            return 2;
        }
        QLocalServer::removeServer(sessionSocketPath);
        if (!sessionServer.listen(sessionSocketPath)) {
            if (forwardOverlayRequestToExistingOverlay(sessionSocketPath, kOverlayFocusRequest)) {
                return kExitForwardedToExistingOverlay;
            }

            std::fprintf(stderr,
                         "apexshot-capture: failed to listen on overlay socket %s: %s\n",
                         sessionSocketPath.toLocal8Bit().constData(),
                         sessionServer.errorString().toLocal8Bit().constData());
            return 2;
        }
    }

    if (recordControlsMode) {
        if (controlDbusDest.isEmpty() || controlSessionId.isEmpty()) {
            std::fprintf(stderr, "apexshot-capture: --record-controls requires --dbus-dest and --session-id\n");
            return 2;
        }

        RecordingControlsWindow controls(
          controlDbusDest,
          controlSessionId,
          QRect(controlCaptureX, controlCaptureY, controlCaptureW, controlCaptureH),
          controlFullscreen,
          controlShowTimer);
        controls.show();
        return app.exec();
    }

    if (captureRegion.isValid()) {
        const auto unavailable = [] {
            std::fprintf(stderr,
                         "apexshot-capture: the area is not on a connected display\n");
            return kExitRegionUnavailable;
        };
        QScreen* screen = QGuiApplication::screenAt(captureRegion.center());
        if (!screen) {
            return unavailable();
        }
        // Cards that just hid must be off the screen before it is read.
        waitForOverlayUnmap();
        QString error;
        if (const auto status = captureSession.prepare(screen, screenshotCursor, error);
            status != ScreenCapture::CaptureStatus::Ok) {
            std::fprintf(stderr,
                         "apexshot-capture: area capture failed: %s\n",
                         error.toLocal8Bit().constData());
            return exitCodeForStatus(status);
        }
        if (!captureSession.captureRect().contains(captureRegion)) {
            return unavailable();
        }
        if (screenshotTimerSeconds > 0
            && !CaptureCountdownPill::run(screen, screenshotTimerSeconds)) {
            return 1;
        }
        QImage frame;
        if (const auto status = captureSession.captureFresh(frame, error);
            status != ScreenCapture::CaptureStatus::Ok) {
            std::fprintf(stderr,
                         "apexshot-capture: area capture failed: %s\n",
                         error.toLocal8Bit().constData());
            return exitCodeForStatus(status);
        }
        QString imagePath;
        QSize imageSize;
        if (!ScreenCapture::cropLogicalSelectionToTempPng(frame,
                                                          captureSession.captureRect(),
                                                          captureRegion,
                                                          imagePath,
                                                          imageSize,
                                                          error)) {
            std::fprintf(stderr,
                         "apexshot-capture: area capture failed: %s\n",
                         error.toLocal8Bit().constData());
            return 2;
        }
        printCaptureScreenJson(imagePath, imageSize);
        return 0;
    }

    if (captureScreenMode) {
        const bool monitorPickerWasShown = QGuiApplication::screens().size() > 1;
        QScreen* screen = MonitorPicker::selectTargetScreen();
        if (!screen) {
            return 1;
        }
        if (monitorPickerWasShown) {
            waitForOverlayUnmap();
        }
        QString error;
        if (const auto status = captureSession.prepare(screen, screenshotCursor, error);
            status != ScreenCapture::CaptureStatus::Ok) {
            std::fprintf(stderr,
                         "apexshot-capture: fullscreen capture failed: %s\n",
                         error.toLocal8Bit().constData());
            return exitCodeForStatus(status);
        }
        if (screenshotTimerSeconds > 0) {
            if (controlShowTimer) {
                if (!CaptureCountdownPill::run(screen, screenshotTimerSeconds)) {
                    return 1;
                }
            } else {
                QThread::sleep(static_cast<unsigned long>(screenshotTimerSeconds));
            }
        }
        QImage image;
        if (const auto status = captureSession.captureFresh(image, error);
            status != ScreenCapture::CaptureStatus::Ok) {
            std::fprintf(stderr,
                         "apexshot-capture: fullscreen capture failed: %s\n",
                         error.toLocal8Bit().constData());
            return exitCodeForStatus(status);
        }
        QString imagePath;
        QSize imageSize;
        if (!ScreenCapture::saveImageToTempPng(image, imagePath, imageSize, error)) {
            std::fprintf(stderr,
                         "apexshot-capture: fullscreen capture failed: %s\n",
                         error.toLocal8Bit().constData());
            return 2;
        }
        printCaptureScreenJson(imagePath, imageSize);
        return 0;
    }

    if (windowCaptureMode && !captureMenuMode) {
        std::fprintf(stderr,
                      "apexshot-capture: legacy direct window capture is disabled; "
                      "use Quick Capture > Shot > Window\n");
        return 2;
    }

    CaptureModeToolbar::Result captureMenuResult;
    if (captureMenuMode) {
        if (captureMenuResultSpecified) {
            switch (selectedCaptureMenuResult.action) {
            case CaptureMenuResult::Action::Display:
                captureMenuResult.action = CaptureModeToolbar::Action::Display;
                break;
            case CaptureMenuResult::Action::Window:
                captureMenuResult.action = CaptureModeToolbar::Action::Window;
                break;
            case CaptureMenuResult::Action::Area:
                captureMenuResult.action = CaptureModeToolbar::Action::Area;
                break;
            }
            captureMenuResult.recording = selectedCaptureMenuResult.recording;
            captureMenuResult.ocr = selectedCaptureMenuResult.ocr;
            captureMenuResult.timerSeconds = selectedCaptureMenuResult.timerSeconds;
            captureMenuResult.microphone = selectedCaptureMenuResult.microphone;
            captureMenuResult.speaker = selectedCaptureMenuResult.speaker;
            captureMenuResult.microphoneDevice = selectedCaptureMenuResult.microphoneDevice;
            captureMenuResult.systemAudioApplication = selectedCaptureMenuResult.speakerApp;
            captureMenuResult.systemAudioProcessId = selectedCaptureMenuResult.speakerAppPid;
        } else {
            // Seed the toolbar's Mic and Speaker items from the saved choices
            // so the menu matches the last recording.
            CaptureModeToolbar::DeviceDefaults toolbarDefaults;
            toolbarDefaults.microphone = initialMic;
            toolbarDefaults.microphoneDevice = initialMicDevice;
            toolbarDefaults.speaker = initialSpeaker;
            toolbarDefaults.systemAudioApplication = initialSpeakerApp;
            toolbarDefaults.systemAudioProcessId = initialSpeakerAppPid;
            toolbarDefaults.systemAudioAppCapture = initialAppAudio;
            // Scrolling capture needs the root window and synthetic input,
            // both of which only the unsandboxed X11 session offers.
            QString scrollError;
            const bool scrollCaptureAvailable =
                !isFlatpakSandboxed()
                && !ScreenCapture::isWaylandSession()
                && Platform::ScrollCaptureSession::available(&scrollError);
            captureMenuResult = CaptureModeToolbar::choose(
                &sessionServer, nullptr, true, false,
                scrollCaptureAvailable, toolbarDefaults);
            if (captureMenuResult.action == CaptureModeToolbar::Action::Cancel) {
                sessionServer.close();
                QLocalServer::removeServer(sessionSocketPath);
                return 1;
            }

            waitForOverlayUnmap();
        }

        const auto returnRecordingRequest = [&](const QRect& geometry, bool window) {
            sessionServer.close();
            QLocalServer::removeServer(sessionSocketPath);
            printRecordingJson(geometry,
                               "record",
                               "video",
                               initialRecControls,
                               captureMenuResult.microphone,
                               captureMenuResult.speaker,
                               captureMenuResult.microphoneDevice,
                               captureMenuResult.systemAudioApplication,
                               captureMenuResult.systemAudioProcessId,
                               false,
                               false,
                               initialClickSize,
                               initialClickColor,
                               initialClickStyle,
                               initialClickAnimate,
                               initialKeySize,
                               initialKeyPosition,
                               initialKeyAppearance,
                               initialKeyBlurBg,
                               initialKeyFilter,
                               initialDisplayRecTime,
                               initialHidpi,
                               initialDoNotDisturb,
                               initialShowCursor,
                               initialRememberSelection,
                               initialDimScreen,
                               initialShowCountdown,
                               initialVideoFormat,
                               initialVideoMaxRes,
                               initialVideoFps,
                               initialRecordMono,
                               initialOpenEditor,
                               false,
                               window);
        };

        if (captureMenuResult.action == CaptureModeToolbar::Action::Window
            && captureMenuResult.scroll) {
            ScreenCapture::X11WindowPick pick;
            QString pickError;
            const auto pickStatus = ScreenCapture::pickX11Window(pick, pickError);
            sessionServer.close();
            QLocalServer::removeServer(sessionSocketPath);
            if (pickStatus == ScreenCapture::WindowPickStatus::Cancelled)
                return 1;
            if (pickStatus == ScreenCapture::WindowPickStatus::Failed) {
                std::fprintf(stderr,
                             "apexshot-capture: scroll window pick failed: %s\n",
                             pickError.toLocal8Bit().constData());
                return 2;
            }
            return runX11ScrollCapture(pick.rect, pick.windowId);
        }

        if (captureMenuResult.recording
            && captureMenuResult.action == CaptureModeToolbar::Action::Window) {
            returnRecordingRequest(QRect(0, 0, 0, 0), true);
            return 0;
        }

        if (captureMenuResult.action == CaptureModeToolbar::Action::Window) {
            QString error;
            if (const auto status = captureSession.prepareWindow(screenshotCursor, error);
                status != ScreenCapture::CaptureStatus::Ok) {
                sessionServer.close();
                QLocalServer::removeServer(sessionSocketPath);
                std::fprintf(stderr,
                             "apexshot-capture: window capture failed: %s\n",
                             error.toLocal8Bit().constData());
                return exitCodeForStatus(status);
            }
            if (!CaptureCountdownPill::run(QGuiApplication::primaryScreen(),
                                           captureMenuResult.timerSeconds)) {
                sessionServer.close();
                QLocalServer::removeServer(sessionSocketPath);
                return 1;
            }

            QImage image;
            const auto captureStatus = captureSession.captureFresh(image, error);
            sessionServer.close();
            QLocalServer::removeServer(sessionSocketPath);
            if (captureStatus != ScreenCapture::CaptureStatus::Ok) {
                std::fprintf(stderr,
                             "apexshot-capture: window capture failed: %s\n",
                             error.toLocal8Bit().constData());
                return exitCodeForStatus(captureStatus);
            }
            QString imagePath;
            QSize imageSize;
            if (!ScreenCapture::saveImageToTempPng(image, imagePath, imageSize, error)) {
                std::fprintf(stderr,
                             "apexshot-capture: window capture failed: %s\n",
                             error.toLocal8Bit().constData());
                return 2;
            }
            imagePath = persistCaptureForStandaloneTest(imagePath, saveOutput);
            printCaptureScreenJson(imagePath, imageSize, captureMenuResult.ocr ? "ocr" : nullptr);
            return 0;
        }

        QScreen* targetScreen = nullptr;
        if (QGuiApplication::screens().size() > 1) {
            targetScreen = MonitorPicker::selectTargetScreen();
            if (!targetScreen) {
                sessionServer.close();
                QLocalServer::removeServer(sessionSocketPath);
                return 1;
            }
            waitForOverlayUnmap();
        } else {
            targetScreen = QGuiApplication::primaryScreen();
        }
        captureMenuResult.screen = targetScreen;

        if (captureMenuResult.action == CaptureModeToolbar::Action::Display) {
            if (captureMenuResult.recording) {
                const QRect displayGeometry = captureMenuResult.screen
                    ? captureMenuResult.screen->geometry()
                    : QGuiApplication::primaryScreen()->geometry();
                returnRecordingRequest(displayGeometry, false);
                return 0;
            }
            QScreen* displayScreen = captureMenuResult.screen
                ? captureMenuResult.screen
                : QGuiApplication::primaryScreen();
            QString error;
            if (const auto status = captureSession.prepare(displayScreen, screenshotCursor, error);
                status != ScreenCapture::CaptureStatus::Ok) {
                sessionServer.close();
                QLocalServer::removeServer(sessionSocketPath);
                std::fprintf(stderr,
                             "apexshot-capture: display capture failed: %s\n",
                             error.toLocal8Bit().constData());
                return exitCodeForStatus(status);
            }
            if (!CaptureCountdownPill::run(displayScreen, captureMenuResult.timerSeconds)) {
                sessionServer.close();
                QLocalServer::removeServer(sessionSocketPath);
                return 1;
            }

            QImage image;
            const auto captureStatus = captureSession.captureFresh(image, error);
            sessionServer.close();
            QLocalServer::removeServer(sessionSocketPath);
            if (captureStatus != ScreenCapture::CaptureStatus::Ok) {
                std::fprintf(stderr,
                             "apexshot-capture: display capture failed: %s\n",
                             error.toLocal8Bit().constData());
                return exitCodeForStatus(captureStatus);
            }
            QString imagePath;
            QSize imageSize;
            if (!ScreenCapture::saveImageToTempPng(image, imagePath, imageSize, error)) {
                std::fprintf(stderr,
                             "apexshot-capture: display capture failed: %s\n",
                             error.toLocal8Bit().constData());
                return 2;
            }
            imagePath = persistCaptureForStandaloneTest(imagePath, saveOutput);
            printCaptureScreenJson(imagePath,
                                   imageSize,
                                   captureMenuResult.ocr ? "ocr" : nullptr,
                                   displayScreen->geometry());
            return 0;
        }

        areaInitMode = true;
        windowCaptureMode = captureMenuResult.action == CaptureModeToolbar::Action::Window;
        timerCaptureEnabled = captureMenuResult.timerSeconds > 0;
        initialCaptureDelaySeconds = captureMenuResult.timerSeconds;
        // Linux compositors do not reliably expose the desktop through a
        // translucent fullscreen window. Capture only after the toolbar action
        // has been chosen and unmapped, then use that image in the selector.
        freezeSelectionBackground = true;
    }

    QPixmap background;
    if (!backgroundPath.isEmpty()) {
        if (!background.load(backgroundPath)) {
            std::fprintf(stderr,
                         "apexshot-capture: failed to load background image: %s\n",
                         backgroundPath.toLocal8Bit().constData());
            return 2;
        }
    }

    const CaptureOverlay::OverlayMode overlayMode =
      crosshairCaptureMode ? CaptureOverlay::OverlayMode::CrosshairCapture
                           : CaptureOverlay::OverlayMode::StandardArea;

    const bool interactiveSelectorMode =
      areaInitMode || crosshairCaptureMode || openRecordingUiMode || windowCaptureMode;

    QScreen* targetScreen = nullptr;
    if (captureMenuMode) {
        targetScreen = captureMenuResult.screen;
    } else if (interactiveOverlayMode) {
        const bool monitorPickerWasShown = QGuiApplication::screens().size() > 1;
        targetScreen = MonitorPicker::selectTargetScreen();
        if (!targetScreen) {
            return 1;
        }
        if (monitorPickerWasShown) {
            waitForOverlayUnmap();
        }
    }

    QImage desktopFreezeImage;
    if (interactiveSelectorMode && !openRecordingUiMode) {
        QString sessionError;
        QScreen* sessionScreen = targetScreen ? targetScreen : QGuiApplication::primaryScreen();
        if (const auto status = captureSession.prepare(sessionScreen, screenshotCursor, sessionError);
            status != ScreenCapture::CaptureStatus::Ok) {
            std::fprintf(stderr,
                         "apexshot-capture: capture session failed: %s\n",
                         sessionError.toLocal8Bit().constData());
            return exitCodeForStatus(status);
        }
        if (freezeSelectionBackground && background.isNull()) {
            QString freezeError;
            if (const auto status = captureSession.captureFresh(desktopFreezeImage, freezeError);
                status != ScreenCapture::CaptureStatus::Ok) {
                std::fprintf(stderr,
                             "apexshot-capture: capture-area freeze failed: %s\n",
                             freezeError.toLocal8Bit().constData());
                return exitCodeForStatus(status);
            }
            std::fprintf(stderr,
                         "apexshot-capture: capture-area freeze ok (%dx%d)\n",
                         desktopFreezeImage.width(),
                         desktopFreezeImage.height());
        }
    }

    QPixmap overlayBackground = background;
    if (overlayBackground.isNull() && !desktopFreezeImage.isNull()) {
        overlayBackground = ScreenCapture::freezeBackgroundForLogicalRect(
          desktopFreezeImage, captureSession.captureRect(), captureSession.captureRect());
        if (overlayBackground.isNull()) {
            std::fprintf(stderr,
                         "apexshot-capture: failed to crop freeze for selected monitor\n");
        }
    }

    // Release popup grabs only after the desktop image includes the menu,
    // but before the selector requests focus. Live selection has no still.
    if ((areaInitMode || crosshairCaptureMode) && !openRecordingUiMode
        && ScreenCapture::isWaylandSession()) {
        QDBusConnection::sessionBus().send(QDBusMessage::createSignal(
            QStringLiteral("/org/apexshot/TrackedWindow"),
            QStringLiteral("org.apexshot.TrackedWindow"),
            QStringLiteral("SelectionReady")));
    }

    std::vector<std::unique_ptr<CaptureOverlay>> overlayWindows;
    overlayWindows.reserve(1);

    auto applyInitialOverlaySettings = [&](CaptureOverlay* overlay) {
        overlay->setSelectionCursorMode(selectionCursor);
        overlay->setShowZoomPreview(showZoomPreview);
        overlay->setFreezeSelectionBackground(freezeSelectionBackground);
        overlay->setInitialCaptureDelaySeconds(initialCaptureDelaySeconds);
        overlay->setInitialRecControls(initialRecControls);
        overlay->setInitialDisplayRecTime(initialDisplayRecTime);
        overlay->setInitialHidpi(initialHidpi);
        overlay->setInitialDoNotDisturb(initialDoNotDisturb);
        overlay->setInitialShowCursor(initialShowCursor);
        overlay->setInitialRecClicks(initialRecClicks);
        overlay->setInitialRecKeystrokes(initialRecKeystrokes);
        overlay->setInitialClickSize(initialClickSize);
        overlay->setInitialClickColor(initialClickColor);
        overlay->setInitialClickStyle(initialClickStyle);
        overlay->setInitialClickAnimate(initialClickAnimate);
        overlay->setInitialKeySize(initialKeySize);
        overlay->setInitialKeyPosition(initialKeyPosition);
        overlay->setInitialKeyAppearance(initialKeyAppearance);
        overlay->setInitialKeyBlurBg(initialKeyBlurBg);
        overlay->setInitialKeyFilter(initialKeyFilter);
        overlay->setInitialRememberSelection(initialRememberSelection);
        overlay->setInitialDimScreen(initialDimScreen);
        overlay->setInitialShowCountdown(initialShowCountdown);
        overlay->setInitialVideoFormat(initialVideoFormat);
        overlay->setInitialVideoMaxRes(initialVideoMaxRes);
        overlay->setInitialVideoFps(initialVideoFps);
        overlay->setInitialRecordMono(initialRecordMono);
        overlay->setInitialOpenEditor(initialOpenEditor);
        overlay->setCaptureSession(&captureSession);
        if (openRecordingUiMode) {
            overlay->openRecordingPanelForShortcut();
        }
    };

    {
        auto overlayWindow = std::make_unique<CaptureOverlay>(
            overlayBackground,
            nullptr,
            timerCaptureEnabled,
            initialMic,
            initialSpeaker,
            overlayMode,
            targetScreen);
        applyInitialOverlaySettings(overlayWindow.get());
        if (captureMenuMode) {
            overlayWindow->setCaptureMenuAreaMode(captureMenuResult.ocr,
                                                  captureMenuResult.timerSeconds);
        } else if (areaInitMode && !openRecordingUiMode) {
            // Tray / CLI / hotkey area capture goes straight into the selector,
            // so drop the retired left tool rail the same way the quick-access
            // capture menu's Area choice does.
            overlayWindow->suppressLegacyToolRail();
        }
        overlayWindows.push_back(std::move(overlayWindow));
    }

    CaptureOverlay* overlay = overlayWindows.front().get();

    QObject::connect(&sessionServer, &QLocalServer::newConnection, [&sessionServer, &overlayWindows, &overlay]() {
        while (QLocalSocket* socket = sessionServer.nextPendingConnection()) {
            QObject::connect(socket, &QLocalSocket::readyRead, [socket, &overlayWindows, &overlay]() {
                const QByteArray payload = socket->readAll().trimmed();
                handleOverlayControlPayload(
                    payload,
                    [&overlayWindows]() {
                        for (const auto& overlayWindow : overlayWindows) {
                            overlayWindow->focusAndRaiseOverlay();
                        }
                    },
                    [&overlayWindows, &overlay]() {
                        for (const auto& overlayWindow : overlayWindows) {
                            overlayWindow->hide();
                        }
                        overlay->requestExit(1);
                    });
            });
            QObject::connect(socket, &QLocalSocket::disconnected, socket, &QObject::deleteLater);
            if (socket->bytesAvailable() > 0) {
                const QByteArray payload = socket->readAll().trimmed();
                handleOverlayControlPayload(
                    payload,
                    [&overlayWindows]() {
                        for (const auto& overlayWindow : overlayWindows) {
                            overlayWindow->focusAndRaiseOverlay();
                        }
                    },
                    [&overlayWindows, &overlay]() {
                        for (const auto& overlayWindow : overlayWindows) {
                            overlayWindow->hide();
                        }
                        overlay->requestExit(1);
                    });
            }
        }
    });

    for (const auto& overlayWindow : overlayWindows) {
        overlayWindow->focusAndRaiseOverlay();
    }
    QApplication::processEvents(QEventLoop::AllEvents, 100);
    // One more raise after the compositor has applied fullscreen / exclusive
    // zone rules (GNOME often settles geometry one frame late). Skip it once a
    // cancel has arrived so the dismissed selector is not shown again.
    if (overlay->requestedExitCode() == CaptureOverlay::kNoExitRequested) {
        for (const auto& overlayWindow : overlayWindows) {
            overlayWindow->focusAndRaiseOverlay();
        }
        QApplication::processEvents(QEventLoop::AllEvents, 100);
    }

    // Align freeze underlay to the *actual* mapped window rect so panel chrome
    // is not painted twice when the compositor maps us into the work area.
    if (!desktopFreezeImage.isNull()) {
        for (const auto& overlayWindow : overlayWindows) {
            const QPoint origin = overlayWindow->mapToGlobal(QPoint(0, 0));
            const QRect mapped(origin, overlayWindow->size());
            if (!mapped.isValid() || mapped.width() <= 0 || mapped.height() <= 0) {
                continue;
            }
            const QPixmap aligned = ScreenCapture::freezeBackgroundForLogicalRect(
              desktopFreezeImage, captureSession.captureRect(), mapped);
            if (!aligned.isNull()) {
                overlayWindow->setFreezeBackground(aligned);
                std::fprintf(stderr,
                             "apexshot-capture: freeze aligned to mapped window "
                             "%dx%d+%d+%d\n",
                             mapped.width(),
                             mapped.height(),
                             mapped.x(),
                             mapped.y());
            }
        }
    }

    // Open the in-overlay window picker only after the overlay is mapped and the
    // freeze is aligned, so window geometry and freeze thumbnails match.
    if (windowCaptureMode) {
        for (const auto& overlayWindow : overlayWindows) {
            overlayWindow->openWindowPickerMode();
            if (captureMenuMode) {
                overlayWindow->setCaptureMenuAreaMode(captureMenuResult.ocr,
                                                      captureMenuResult.timerSeconds);
            }
        }
    }

    // Restore last selection only if it intersects the chosen monitor.
    if (!restoreSel.isNull() && restoreSel.isValid()) {
        for (const auto& overlayWindow : overlayWindows) {
            const QPoint overlayGlobalOrigin = overlayWindow->desktopOriginForLocalCoordinates();
            const QRect overlayGeometry(overlayGlobalOrigin, overlayWindow->geometry().size());
            if (overlayGeometry.intersects(restoreSel)) {
                overlayWindow->setInitialSelection(
                    restoreSel.translated(-overlayGlobalOrigin.x(), -overlayGlobalOrigin.y()));
                overlayWindow->update();
            }
        }
    }

    // A cancel from the control socket (or Escape) and a fast selection can
    // both land while the startup pumps above are draining events. Qt ignores
    // QApplication::exit() while no event loop is running, so honour the
    // remembered request instead of entering a loop that would sit on a
    // selector the user already dismissed or confirmed.
    const int startupExitCode = overlay->requestedExitCode();
    if (startupExitCode != CaptureOverlay::kNoExitRequested) {
        std::fprintf(stderr,
                     "apexshot-capture: exit requested during startup (code %d)\n",
                     startupExitCode);
    }
    const int ret = startupExitCode == CaptureOverlay::kNoExitRequested
                      ? app.exec()
                      : startupExitCode;
    if (interactiveOverlayMode) {
        sessionServer.close();
        QLocalServer::removeServer(sessionSocketPath);
    }

    for (const auto& overlayWindow : overlayWindows) {
        if (overlayWindow->selectionConfirmed()
            || (ret == kExitRecordConfigUpdated && overlayWindow->recordConfigRequested())) {
            overlay = overlayWindow.get();
            break;
        }
    }
    for (const auto& overlayWindow : overlayWindows) {
        overlayWindow->hide();
    }
    QApplication::processEvents(QEventLoop::AllEvents, 50);

    if (ret == 3) {
        // Window capture requested via toolbar button
        return 3;
    }
    if (ret == kExitRecordConfigUpdated) {
        if (areaInitMode && overlay->recordConfigRequested()) {
            const QRect sel = overlay->selection();
            const QRect selGlobal = overlay->desktopSelection();
            const char* recordType = "video";
            printRecordingJson(selGlobal, "record-config", recordType,
                               overlay->recordControlsEnabled(),
                               overlay->recordMicEnabled(),
                               overlay->recordSpeakerEnabled(),
                               initialMicDevice,
                               initialSpeakerApp,
                               initialSpeakerAppPid,
                               overlay->recordClicksEnabled(),
                               overlay->recordKeystrokesEnabled(),
                               overlay->recordClickSize(),
                               overlay->recordClickColor(),
                               overlay->recordClickStyle(),
                               overlay->recordClickAnimate(),
                               overlay->recordKeySize(),
                               overlay->recordKeyPosition(),
                               overlay->recordKeyAppearance(),
                               overlay->recordKeyBlurBg(),
                               overlay->recordKeyFilter(),
                               overlay->recordDisplayRecTime(),
                               overlay->recordHidpiEnabled(),
                               overlay->recordDoNotDisturb(),
                               overlay->recordShowCursor(),
                               overlay->recordRememberSelection(),
                               overlay->recordDimScreen(),
                               overlay->recordShowCountdown(),
                               overlay->recordVideoFormat(),
                               overlay->recordVideoMaxRes(),
                               overlay->recordVideoFps(),
                               overlay->recordMono(),
                               overlay->recordOpenEditor(),
                               overlay->recordFullscreen());
            return kExitRecordConfigUpdated;
        }
        std::fprintf(stderr,
                     "apexshot-capture: record-config exit requested without explicit record-config state\n");
        return 2;
    }
    if (ret != 0) {
        std::fprintf(stderr, "apexshot-capture: event loop exited with code %d\n", ret);
        return 1;
    }

    if (areaInitMode && captureMenuResult.scroll) {
        const QRect selection = overlay->desktopSelection();
        if (selection.width() < 32 || selection.height() < 32) {
            std::fprintf(stderr, "apexshot-capture: scroll capture region is too small\n");
            return 2;
        }
        QScreen* screen = targetScreen ? targetScreen : QGuiApplication::primaryScreen();
        const qreal dpr = screen ? screen->devicePixelRatio() : 1.0;
        const QRect region(
            qRound(selection.x() * dpr),
            qRound(selection.y() * dpr),
            qRound(selection.width() * dpr),
            qRound(selection.height() * dpr));
        return runX11ScrollCapture(region, 0);
    }

    if (areaInitMode && overlay->scrollCaptureCompleted()) {
        const QString scrollPath = overlay->scrollCapturePath();
        const QSize scrollSize = overlay->scrollCaptureSize();
        if (scrollPath.isEmpty() || scrollSize.isEmpty() || !QFileInfo::exists(scrollPath)) {
            std::fprintf(stderr,
                         "apexshot-capture: scroll capture completed but output is missing\n");
            return 2;
        }
        printCaptureScreenJson(scrollPath, scrollSize, "scroll");
        return 0;
    }

    const int captureDelaySeconds = captureMenuMode
        ? captureMenuResult.timerSeconds
        : screenshotTimerSeconds;
    if ((areaInitMode || crosshairCaptureMode || windowCaptureMode)
        && !overlay->recordRequested()
        && captureDelaySeconds > 0) {
        const QRect fadeRect = windowCaptureMode ? overlay->desktopSelection() : QRect();
        if (!CaptureCountdownPill::run(targetScreen,
                                       captureDelaySeconds,
                                       fadeRect)) {
            return 1;
        }
    }

    // Window picker may have already captured the real window surface
    // (Shell.Screenshot.screenshot_window) — prefer that over freeze crop.
    if (overlay->hasPreCapturedImage() && captureDelaySeconds > 0) {
        QFile::remove(overlay->preCapturedImagePath());
    }
    if (overlay->hasPreCapturedImage() && captureDelaySeconds == 0) {
        QString path = overlay->preCapturedImagePath();
        QImage image(path);
        if (!image.isNull() && QFileInfo::exists(path)) {
            std::fprintf(stderr,
                         "apexshot-capture: using pre-captured window surface "
                         "(%dx%d)\n",
                         image.width(),
                         image.height());
            path = persistCaptureForStandaloneTest(path, saveOutput);
            printCaptureScreenJson(path,
                                   image.size(),
                                   nullptr,
                                   captureMenuMode && targetScreen
                                       ? targetScreen->geometry()
                                       : QRect());
            return 0;
        }
        std::fprintf(stderr,
                     "apexshot-capture: pre-captured window path missing/invalid; "
                     "falling back to selection crop\n");
    }

    const QRect sel = overlay->selection();
    if (sel.isEmpty()) {
        std::fprintf(stderr, "apexshot-capture: empty selection\n");
        return 2;
    }

    // Handle recording request
    if (overlay->recordRequested()) {
        const char* recordType = "video";
        const QRect selGlobal = overlay->desktopSelection();
        printRecordingJson(selGlobal, "record", recordType,
                           overlay->recordControlsEnabled(),
                           overlay->recordMicEnabled(),
                           overlay->recordSpeakerEnabled(),
                           initialMicDevice,
                           initialSpeakerApp,
                           initialSpeakerAppPid,
                           overlay->recordClicksEnabled(),
                           overlay->recordKeystrokesEnabled(),
                           overlay->recordClickSize(),
                           overlay->recordClickColor(),
                           overlay->recordClickStyle(),
                           overlay->recordClickAnimate(),
                           overlay->recordKeySize(),
                           overlay->recordKeyPosition(),
                           overlay->recordKeyAppearance(),
                           overlay->recordKeyBlurBg(),
                           overlay->recordKeyFilter(),
                           overlay->recordDisplayRecTime(),
                           overlay->recordHidpiEnabled(),
                           overlay->recordDoNotDisturb(),
                           overlay->recordShowCursor(),
                           overlay->recordRememberSelection(),
                           overlay->recordDimScreen(),
                           overlay->recordShowCountdown(),
                           overlay->recordVideoFormat(),
                           overlay->recordVideoMaxRes(),
                           overlay->recordVideoFps(),
                           overlay->recordMono(),
                           overlay->recordOpenEditor(),
                           overlay->recordFullscreen());
        return 0;
    }

    if (areaInitMode || crosshairCaptureMode || windowCaptureMode) {
        const bool ocrRequested = overlay->ocrRequested();
        const bool fullscreenRequested = overlay->recordFullscreen();
        const QRect selGlobal = overlay->desktopSelection();
        const bool isWayland = qEnvironmentVariableIsSet("WAYLAND_DISPLAY");

        QString imagePath;
        QSize imageSize;
        QString error;
        bool ok = false;

        if (!desktopFreezeImage.isNull()
            && !fullscreenRequested
            && !windowCaptureMode
            && captureDelaySeconds == 0) {
            ok = ScreenCapture::cropLogicalSelectionToTempPng(desktopFreezeImage,
                                                              captureSession.captureRect(),
                                                              selGlobal,
                                                              imagePath,
                                                              imageSize,
                                                              error);
            if (ok) {
                std::fprintf(stderr,
                             "apexshot-capture: cropped selection from freeze "
                             "(%dx%d)\n",
                             imageSize.width(),
                             imageSize.height());
            } else {
                std::fprintf(stderr,
                             "apexshot-capture: freeze crop failed (%s); "
                             "falling back to live capture\n",
                             error.toLocal8Bit().constData());
            }
        }

        if (!ok) {
            if (isWayland) {
                QApplication::processEvents(QEventLoop::AllEvents, 50);
                const int settleMs = windowCaptureMode
                    ? 450
                    : ((captureMenuMode && captureMenuResult.timerSeconds > 0)
                           ? 350
                           : (crosshairCaptureMode ? 220 : 180));
                QThread::msleep(settleMs);
                QApplication::processEvents(QEventLoop::AllEvents, 50);
            }

            QImage frame;
            const ScreenCapture::CaptureStatus status = captureSession.captureFresh(frame, error);
            if (status != ScreenCapture::CaptureStatus::Ok) {
                std::fprintf(stderr,
                             "apexshot-capture: area capture failed: %s\n",
                             error.toLocal8Bit().constData());
                return exitCodeForStatus(status);
            }
            ok = fullscreenRequested
                ? ScreenCapture::saveImageToTempPng(frame, imagePath, imageSize, error)
                : ScreenCapture::cropLogicalSelectionToTempPng(frame,
                                                               captureSession.captureRect(),
                                                               selGlobal,
                                                               imagePath,
                                                               imageSize,
                                                               error);
        }
        if (!ok) {
            std::fprintf(stderr,
                         "apexshot-capture: area capture failed: %s\n",
                         error.toLocal8Bit().constData());
            return 2;
        }
        imagePath = persistCaptureForStandaloneTest(imagePath, saveOutput);
        printCaptureScreenJson(
          imagePath,
          imageSize,
          crosshairCaptureMode ? "area" : (ocrRequested ? "ocr" : "area"),
          captureMenuMode && targetScreen ? targetScreen->geometry() : QRect(),
          fullscreenRequested || windowCaptureMode || ocrRequested ? QRect() : selGlobal);
    } else {
        const QRect selGlobal = overlay->desktopSelection();
        std::printf("{\"x\":%d,\"y\":%d,\"width\":%d,\"height\":%d}\n",
                    selGlobal.x(),
                    selGlobal.y(),
                    selGlobal.width(),
                    selGlobal.height());
        std::fflush(stdout);
    }

    return 0;
}
