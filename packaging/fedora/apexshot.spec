Name:           apexshot
Version:        0.4.1
Release:        1%{?dist}
Summary:        Linux screenshot, annotation, OCR, and screen recording tool
License:        GPL-3.0-or-later
URL:            https://github.com/apex-shot/apexshot
Source0:        https://github.com/apex-shot/apexshot/archive/v%{version}/%{name}-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  clang
BuildRequires:  cmake
BuildRequires:  dbus-devel
BuildRequires:  gcc-c++
BuildRequires:  git
BuildRequires:  gtk4-devel
BuildRequires:  gtk4-layer-shell-devel
BuildRequires:  libadwaita-devel
BuildRequires:  pipewire-devel
BuildRequires:  pkgconf-pkg-config
BuildRequires:  qt5-qtbase-devel
BuildRequires:  qt5-qtx11extras-devel
BuildRequires:  tesseract-devel
BuildRequires:  libXtst-devel
BuildRequires:  desktop-file-utils
BuildRequires:  hicolor-icon-theme
BuildRequires:  pkgconfig(gstreamer-1.0)
BuildRequires:  pkgconfig(gstreamer-app-1.0)
BuildRequires:  pkgconfig(gstreamer-video-1.0)

Requires:       curl
Requires:       (ffmpeg-free or ffmpeg)
Requires:       gstreamer1-plugins-base
Requires:       gstreamer1-plugins-good
Requires:       gstreamer1-plugins-bad-free
Requires:       gstreamer1-plugin-libav
# Fedora's libav plugin has no H.264 decoder, and the video editor preview
# decodes recordings through GStreamer. The plugin comes from Fedora's
# openh264 repository, which is enabled by default, hence Recommends.
Recommends:     gstreamer1-plugin-openh264
Requires:       pipewire
Requires:       pipewire-pulseaudio
# pactl lists and picks the audio sources a recording captures.
Requires:       pulseaudio-utils
Requires:       tesseract
Requires:       unzip
Requires:       wget
Requires:       wl-clipboard
Requires:       xdg-desktop-portal
Requires:       xdg-utils
# Loaded at run time by the editors and Settings.
Requires:       vulkan-loader
Requires:       libxkbcommon-x11
Recommends:     mesa-vulkan-drivers
Recommends:     xdg-desktop-portal-gnome
Recommends:     xdg-desktop-portal-kde
Recommends:     xdg-desktop-portal-gtk

%description
ApexShot is an open-source Linux screenshot, annotation, OCR, and screen
recording tool with Wayland portal and PipeWire support.

%prep
%autosetup -n %{name}-%{version}

%build
APEXSHOT_STUDIO_VERIFY_KEY="%{getenv:APEXSHOT_STUDIO_VERIFY_KEY}" \
APEXSHOT_STUDIO_RELEASE_TIMESTAMP="%{getenv:APEXSHOT_STUDIO_RELEASE_TIMESTAMP}" \
cargo build --release

%install
install -Dm0755 target/release/apexshot %{buildroot}%{_bindir}/apexshot
install -Dm0755 target/release/apexshot-capture %{buildroot}%{_bindir}/apexshot-capture
install -Dm0755 packaging/deb/apexshot-native-host %{buildroot}%{_bindir}/apexshot-native-host

install -Dm0644 packaging/io.github.codegoddy.apexshot.desktop %{buildroot}%{_datadir}/applications/io.github.codegoddy.apexshot.desktop
install -Dm0644 packaging/io.github.codegoddy.apexshot.metainfo.xml %{buildroot}%{_datadir}/metainfo/io.github.codegoddy.apexshot.metainfo.xml
install -Dm0644 packaging/apexshot-daemon.desktop %{buildroot}%{_sysconfdir}/xdg/autostart/apexshot.desktop
install -Dm0644 packaging/apexshot.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/apexshot.svg
install -Dm0644 packaging/apexshot.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.codegoddy.apexshot.svg
install -Dm0644 packaging/apexshot-recording.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/apexshot-recording.svg
install -Dm0644 packaging/apexshot-recording.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/io.github.codegoddy.apexshot-recording.svg
install -Dm0644 packaging/apexshot.svg %{buildroot}%{_datadir}/pixmaps/apexshot.svg

install -Dm0644 native-host/io.github.codegoddy.apexshot.json %{buildroot}%{_sysconfdir}/opt/chrome/NativeMessagingHosts/io.github.codegoddy.apexshot.json
install -Dm0644 native-host/io.github.codegoddy.apexshot.json %{buildroot}%{_sysconfdir}/chromium/NativeMessagingHosts/io.github.codegoddy.apexshot.json

extension_dir=%{buildroot}%{_datadir}/gnome-shell/extensions/apexshot-gnome-integration@apexshot.github.io
install -d "${extension_dir}"
install -Dm0644 gnome-extension/metadata.json "${extension_dir}/metadata.json"
install -Dm0644 gnome-extension/extension.js "${extension_dir}/extension.js"
install -Dm0644 gnome-extension/cursor-classifier.js "${extension_dir}/cursor-classifier.js"
install -Dm0644 gnome-extension/press-tracker.js "${extension_dir}/press-tracker.js"
install -Dm0644 gnome-extension/shell-overlay.js "${extension_dir}/shell-overlay.js"
install -Dm0644 gnome-extension/window-list.js "${extension_dir}/window-list.js"
install -Dm0644 gnome-extension/preview-stacking.js "${extension_dir}/preview-stacking.js"
install -Dm0644 gnome-extension/daemon-ownership.js "${extension_dir}/daemon-ownership.js"
install -Dm0644 gnome-extension/capture-menu-placement.js "${extension_dir}/capture-menu-placement.js"

for img in src/capture/editor/background-images/*.jpg; do
    install -Dm0644 "${img}" "%{buildroot}%{_datadir}/apexshot/background-images/$(basename "${img}")"
done

for snd in assets/sounds/*.ogg; do
    install -Dm0644 "${snd}" "%{buildroot}%{_datadir}/apexshot/sounds/$(basename "${snd}")"
done

# Title fonts and their licences.
for font in assets/fonts/library/*; do
    install -Dm0644 "${font}" "%{buildroot}%{_datadir}/apexshot/fonts/$(basename "${font}")"
done

install -Dm0644 assets/upscaling/LICENSE %{buildroot}%{_licensedir}/%{name}/upscaling.LICENSE
install -Dm0644 assets/face-redaction/LICENSE %{buildroot}%{_licensedir}/%{name}/face-redaction.LICENSE
install -Dm0644 assets/text-redaction/LICENSE %{buildroot}%{_licensedir}/%{name}/text-redaction.LICENSE
install -Dm0644 assets/upscaling/README.md %{buildroot}%{_docdir}/%{name}/upscaling.md

if [ -d target/locale ]; then
    for mo in target/locale/*/LC_MESSAGES/apexshot.mo; do
        [ -f "$mo" ] || continue
        lang=$(basename "$(dirname "$(dirname "$mo")")")
        install -Dm0644 "$mo" "%{buildroot}%{_datadir}/locale/${lang}/LC_MESSAGES/apexshot.mo"
    done
fi

%post
if [ -x %{_bindir}/update-desktop-database ]; then
    %{_bindir}/update-desktop-database -q %{_datadir}/applications || :
fi
if [ -x %{_bindir}/gtk-update-icon-cache ]; then
    %{_bindir}/gtk-update-icon-cache -q %{_datadir}/icons/hicolor || :
fi

%postun
if [ -x %{_bindir}/update-desktop-database ]; then
    %{_bindir}/update-desktop-database -q %{_datadir}/applications || :
fi
if [ -x %{_bindir}/gtk-update-icon-cache ]; then
    %{_bindir}/gtk-update-icon-cache -q %{_datadir}/icons/hicolor || :
fi

%files
%license LICENSE
%license %{_licensedir}/%{name}/upscaling.LICENSE
%license %{_licensedir}/%{name}/face-redaction.LICENSE
%license %{_licensedir}/%{name}/text-redaction.LICENSE
%doc README.md
%doc %{_docdir}/%{name}/upscaling.md
%{_bindir}/apexshot
%{_bindir}/apexshot-capture
%{_bindir}/apexshot-native-host
%{_datadir}/applications/io.github.codegoddy.apexshot.desktop
%{_datadir}/metainfo/io.github.codegoddy.apexshot.metainfo.xml
%config %{_sysconfdir}/xdg/autostart/apexshot.desktop
%{_datadir}/icons/hicolor/scalable/apps/apexshot.svg
%{_datadir}/icons/hicolor/scalable/apps/io.github.codegoddy.apexshot.svg
%{_datadir}/icons/hicolor/scalable/apps/apexshot-recording.svg
%{_datadir}/icons/hicolor/scalable/apps/io.github.codegoddy.apexshot-recording.svg
%{_datadir}/pixmaps/apexshot.svg
%{_datadir}/locale/*/LC_MESSAGES/apexshot.mo
%dir %{_sysconfdir}/opt
%dir %{_sysconfdir}/opt/chrome
%dir %{_sysconfdir}/opt/chrome/NativeMessagingHosts
%config %{_sysconfdir}/opt/chrome/NativeMessagingHosts/io.github.codegoddy.apexshot.json
%dir %{_sysconfdir}/chromium
%dir %{_sysconfdir}/chromium/NativeMessagingHosts
%config %{_sysconfdir}/chromium/NativeMessagingHosts/io.github.codegoddy.apexshot.json
%{_datadir}/gnome-shell/extensions/apexshot-gnome-integration@apexshot.github.io/
%{_datadir}/apexshot/

%changelog
* Mon Dec 07 2026 codegoddy <codegoddy@gmail.com> - 0.4.1-1
- Quick Access cards stack on Linux, stay above other windows, and glide as they close
- Quick Access uploads show progress with a Cancel button and confirm the copied share link
- Wayland screenshots reach the selector without a PNG encode in between
- Redact faces and private text in the video editor (Studio)
- Studio licences renew their device lease before it runs out
* Sat Nov 28 2026 codegoddy <codegoddy@gmail.com> - 0.4.0-1
- Screenshots are named from their window and on-screen text
- Search History by any word a screenshot showed
- Connecting Cloud fills in the sign-in code for you
- Multi-monitor recording on Hyprland, Sway, and Niri records the chosen display
- AI names (Beta) with a local model for Studio

* Wed Nov 25 2026 codegoddy <codegoddy@gmail.com> - 0.3.2-1
- Pick the Mic and Speaker devices from the recording toolbar, with live levels
- Record every app, one app, or no system sound
- Faster downloads and updates from ApexShot's own download servers
- Recordings started without the controls bar can be stopped from the tray or CLI

* Mon Nov 23 2026 codegoddy <codegoddy@gmail.com> - 0.3.1-1
- ApexShot on X11 desktops such as Cinnamon, Xfce, and MATE, with scrolling capture
- Screen recording on Fedora, with cursor, clicks, and Auto Zoom on KDE Plasma
- Look presets in the video editor
- One Hide cursor switch for the whole video
- Three free Studio exports and one-step Studio activation
- Cloud limit cards that name the limit an upload hit

* Thu Nov 19 2026 codegoddy <codegoddy@gmail.com> - 0.3.0-1
- First Windows build (beta)
- Redesigned image and video editors with the zoom camera and compact timelines
- Recording sound, keystroke captions and recording markers in the video editor
- Upload progress and automatic saving in the editors
- Standalone update window and redesigned onboarding

* Mon Oct 19 2026 codegoddy <codegoddy@gmail.com> - 0.2.36-1
- Neural upscaling for small captures in Studio exports
- Motion exports that match the editor preview's framing and colour
- Signed offline Studio activation with update eligibility

* Mon Sep 07 2026 codegoddy <codegoddy@gmail.com> - 0.2.35-1
- Video editor redesign with crop, clips, cursor, and auto-zoom
- In-app update notifications and UI localization
- GNOME pointer accuracy and portal-only Flatpak packaging

* Mon Aug 03 2026 codegoddy <codegoddy@gmail.com> - 0.2.34-1
- History window for screenshots, recordings, and cloud uploads
- Image editor redesign and chrome polish
- Double-click history cards to open in the default app

* Tue Jul 21 2026 codegoddy <codegoddy@gmail.com> - 0.2.33-1
- First-run activation: start tray daemon after install and on app open
- Onboarding How to capture step, hotkey table, test screenshot, card UI polish
- Install scripts skip re-download when already on latest; open app after install

* Fri Jul 17 2026 codegoddy <codegoddy@gmail.com> - 0.2.32-1
- Fix image editor upload to persist canvas edits before uploading

* Sun Jul 12 2026 codegoddy <codegoddy@gmail.com> - 0.2.31-1
- KDE/Fedora capture UX, KWin-native screencast, and recording support notes

* Sun Jul 12 2026 codegoddy <codegoddy@gmail.com> - 0.2.30-1
- Cloud upload (ApexShot + XBackBone), editor/recording fixes, and upload double-click guard

* Wed Jun 24 2026 codegoddy <codegoddy@gmail.com> - 0.2.29-1
- KDE portal hotkey listener fixes and Fedora install/update improvements

* Tue Jun 23 2026 codegoddy <codegoddy@gmail.com> - 0.2.28-1
- Initial Fedora RPM recipe
