Name:           apexshot
Version:        0.4.1
Release:        0
Summary:        Linux screenshot, annotation, OCR, and screen recording tool
License:        GPL-3.0-or-later
URL:            https://github.com/apex-shot/apexshot
Source0:        https://github.com/apex-shot/apexshot/archive/v%{version}.tar.gz#/%{name}-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  clang
BuildRequires:  cmake
BuildRequires:  dbus-1-devel
BuildRequires:  fdupes
BuildRequires:  gcc-c++
BuildRequires:  git
BuildRequires:  gtk4-devel
BuildRequires:  gtk4-layer-shell-devel
BuildRequires:  libQt5Core-devel
BuildRequires:  libQt5DBus-devel
BuildRequires:  libQt5Network-devel
BuildRequires:  libQt5Widgets-devel
BuildRequires:  libadwaita-devel
BuildRequires:  libarchive-devel
BuildRequires:  libcurl-devel
BuildRequires:  libqt5-qtx11extras-devel
BuildRequires:  libXtst-devel
BuildRequires:  hicolor-icon-theme
BuildRequires:  pkgconf-pkg-config
BuildRequires:  pipewire-devel
BuildRequires:  rust
BuildRequires:  tesseract-ocr-devel
BuildRequires:  update-desktop-files
BuildRequires:  pkgconfig(gstreamer-1.0)
BuildRequires:  pkgconfig(gstreamer-app-1.0)
BuildRequires:  pkgconfig(gstreamer-video-1.0)

Requires:       curl
Requires:       ffmpeg
Requires:       gstreamer-plugins-base
Requires:       gstreamer-plugins-good
Requires:       gstreamer-plugins-bad
Requires:       gstreamer-plugin-pipewire
Requires:       pipewire
Requires:       pipewire-pulseaudio
Requires:       tesseract-ocr
Requires:       unzip
Requires:       wget
Requires:       wl-clipboard
Requires:       xdg-desktop-portal
Requires:       xdg-utils
# Loaded at run time by the editors and Settings.
Requires:       libvulkan1
Requires:       libxkbcommon-x11-0
Recommends:     libvulkan_intel
Recommends:     libvulkan_radeon
Recommends:     libvulkan_lvp
Recommends:     xdg-desktop-portal-gnome
Recommends:     xdg-desktop-portal-kde
Recommends:     xdg-desktop-portal-wlr

%description
ApexShot is an open-source Linux screenshot, annotation, OCR, and screen
recording tool with Wayland portal and PipeWire support.

%prep
%autosetup

%build
# Pin the cargo target directory to the build tree so the build is hermetic.
# An inherited CARGO_TARGET_DIR (for example a shared cargo cache exported by
# the caller) must not redirect the release binaries out of %{_builddir},
# otherwise %install cannot find them.
export CARGO_TARGET_DIR="%{_builddir}/%{name}-%{version}/target"
APEXSHOT_STUDIO_VERIFY_KEY="%{getenv:APEXSHOT_STUDIO_VERIFY_KEY}" \
APEXSHOT_STUDIO_RELEASE_TIMESTAMP="%{getenv:APEXSHOT_STUDIO_RELEASE_TIMESTAMP}" \
cargo build --release

%install
install -Dm0755 target/release/apexshot %{buildroot}%{_bindir}/apexshot
install -Dm0755 target/release/apexshot-capture %{buildroot}%{_bindir}/apexshot-capture
install -Dm0755 packaging/deb/apexshot-native-host %{buildroot}%{_bindir}/apexshot-native-host
# Pin the wrapper's interpreter: `/usr/bin/env bash` trips rpmlint's
# env-script-interpreter check.
sed -i '1s|^#!/usr/bin/env bash$|#!/bin/bash|' %{buildroot}%{_bindir}/apexshot-native-host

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

%fdupes %{buildroot}%{_datadir}

%post
%desktop_database_post
%icon_theme_cache_post

%postun
%desktop_database_postun
%icon_theme_cache_postun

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
%dir %{_sysconfdir}/opt/chrome
%dir %{_sysconfdir}/opt/chrome/NativeMessagingHosts
%config %{_sysconfdir}/opt/chrome/NativeMessagingHosts/io.github.codegoddy.apexshot.json
%dir %{_sysconfdir}/chromium
%dir %{_sysconfdir}/chromium/NativeMessagingHosts
%config %{_sysconfdir}/chromium/NativeMessagingHosts/io.github.codegoddy.apexshot.json
%{_datadir}/gnome-shell/extensions/apexshot-gnome-integration@apexshot.github.io/
%{_datadir}/apexshot/

%changelog
* Mon Dec 07 2026 codegoddy <codegoddy@gmail.com> - 0.4.1-0
- Quick Access cards stack on Linux, stay above other windows, and glide as they close
- Quick Access uploads show progress with a Cancel button and confirm the copied share link
- Wayland screenshots reach the selector without a PNG encode in between
- Redact faces and private text in the video editor (Studio)
- Studio licences renew their device lease before it runs out
* Sat Nov 28 2026 codegoddy <codegoddy@gmail.com> - 0.4.0-0
- Screenshots are named from their window and on-screen text
- Search History by any word a screenshot showed
- Connecting Cloud fills in the sign-in code for you
- Multi-monitor recording on Hyprland, Sway, and Niri records the chosen display
- AI names (Beta) with a local model for Studio

* Wed Nov 25 2026 codegoddy <codegoddy@gmail.com> - 0.3.2-0
- Pick the Mic and Speaker devices from the recording toolbar, with live levels
- Record every app, one app, or no system sound
- Faster downloads and updates from ApexShot's own download servers
- Recordings started without the controls bar can be stopped from the tray or CLI

* Mon Nov 23 2026 codegoddy <codegoddy@gmail.com> - 0.3.1-0
- ApexShot on X11 desktops such as Cinnamon, Xfce, and MATE, with scrolling capture
- Screen recording on Fedora, with cursor, clicks, and Auto Zoom on KDE Plasma
- Look presets in the video editor
- One Hide cursor switch for the whole video
- Three free Studio exports and one-step Studio activation
- Cloud limit cards that name the limit an upload hit

* Thu Nov 19 2026 codegoddy <codegoddy@gmail.com> - 0.3.0-0
- First Windows build (beta)
- Redesigned image and video editors with the zoom camera and compact timelines
- Recording sound, keystroke captions and recording markers in the video editor
- Upload progress and automatic saving in the editors
- Standalone update window and redesigned onboarding

* Mon Oct 19 2026 codegoddy <codegoddy@gmail.com> - 0.2.36-0
- Neural upscaling for small captures in Studio exports
- Motion exports that match the editor preview's framing and colour
- Signed offline Studio activation with update eligibility

* Fri Oct 09 2026 codegoddy <codegoddy@gmail.com> - 0.2.35-0
- Initial openSUSE Tumbleweed RPM recipe
