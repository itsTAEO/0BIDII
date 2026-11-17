# Self-contained noarch RPM that doesn't depend on the build host's Python
# version: the app lives in /usr/lib/0bidii and /usr/bin/0bidii runs it with
# whatever python3 Fedora ships. Dependencies come from Fedora's repos.
#
# Build anywhere rpmbuild exists:  ./packaging/fedora/make-prebuilt-rpm.sh
# Install on Fedora:               sudo dnf install ./0bidii-*.noarch.rpm

%global app_id io.github.zerobidii.ZeroBIDII
%global appdir /usr/lib/0bidii
# Pure Python, no compiled code: skip host-specific post-processing (bytecode, strip)
%global __os_install_post %{nil}
%global debug_package %{nil}

Name:           0bidii
Version:        0.10.0
Release:        1
Summary:        OBD-II live data, logging and safety-checked service tools for a Civic Si
License:        MIT
Source0:        %{name}-%{version}.tar.gz
BuildArch:      noarch
AutoReqProv:    no

Requires:       python3 >= 3.10
Requires:       python3-pyserial
Requires:       python3-rich
Requires:       python3-mcp
# QR code for pairing your phone with Link (works without it, you'd just type the address)
Recommends:     python3-qrcode
Requires:       /bin/sh
# The app window (GTK 4 + WebKitGTK); `0bidii gauge` still works in a browser without them
Requires:       python3-gobject
Requires:       gtk4
Requires:       webkitgtk6.0
# bluetoothctl powers the in-app pairing mode
Recommends:     bluez
Suggests:       bluez-deprecated

# Lets dnf upgrade cleanly from installs made before the rename
Obsoletes:      civic-obd < 0.5.0
Provides:       civic-obd = %{version}-%{release}
Obsoletes:      0bidi < 0.7.0
Provides:       0bidi = %{version}-%{release}

%description
0BIDII: live gauges (browser and terminal), in-app Bluetooth pairing, CSV drive
logging, trouble codes and a Claude Desktop connector for a 2023 Honda Civic
Si, using an ELM327 adapter such as the Veepeak OBDCheck BLE.
Read-only by default. Clearing codes, module resets and expert writes need the car
stopped, engine off, battery 12 V+ and a typed confirmation; ECU flashing is never sent.

%prep
%autosetup -n %{name}-%{version}

%build
# nothing to build

%install
install -d %{buildroot}%{appdir}/zerobidii/web %{buildroot}%{appdir}/zerobidii/link
install -pm 0644 zerobidii/*.py %{buildroot}%{appdir}/zerobidii/
install -pm 0644 zerobidii/link/*.py %{buildroot}%{appdir}/zerobidii/link/
install -pm 0644 zerobidii/web/*.html zerobidii/web/*.png %{buildroot}%{appdir}/zerobidii/web/

install -d %{buildroot}%{_bindir}
cat > %{buildroot}%{_bindir}/0bidii <<'EOF'
#!/bin/sh
export PYTHONPATH="%{appdir}${PYTHONPATH:+:$PYTHONPATH}"
export OBIDI_LAUNCHER="%{_bindir}/0bidii"
# Never drop bytecode caches into /usr/lib/0bidii (keeps uninstall clean even after sudo use)
export PYTHONDONTWRITEBYTECODE=1
exec /usr/bin/python3 -m zerobidii.cli "$@"
EOF
chmod 0755 %{buildroot}%{_bindir}/0bidii
install -pm 0755 packaging/fedora/0bidii-launch %{buildroot}%{_bindir}/0bidii-launch

install -Dpm 0644 packaging/flatpak/%{app_id}.desktop %{buildroot}%{_datadir}/applications/%{app_id}.desktop
install -Dpm 0644 packaging/flatpak/%{app_id}.metainfo.xml %{buildroot}%{_datadir}/metainfo/%{app_id}.metainfo.xml
install -Dpm 0644 packaging/flatpak/%{app_id}.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/%{app_id}.svg

%check
export PYTHONPATH=%{buildroot}%{appdir}
export OBIDI_HOME=$(mktemp -d)
python3 -m pytest -q tests

%files
%license LICENSE
%doc README.md
%{appdir}/
%{_bindir}/0bidii
%{_bindir}/0bidii-launch
%{_datadir}/applications/%{app_id}.desktop
%{_datadir}/metainfo/%{app_id}.metainfo.xml
%{_datadir}/icons/hicolor/scalable/apps/%{app_id}.svg

%changelog
* Mon Nov 16 2026 0BIDII contributors - 0.10.0-1
- 0BIDII Link merged in: fuel, range, mileage, oil life, warning lights and battery, HondaLink style
- iPhone-friendly Link web app: share from the Phone button, a car box (`0bidii link serve --push`) or a relay (`0bidii link relay`)
- Oil-life estimator that learns from your dash, plus a read-only hunter for Honda's real oil-life value

* Sun Nov 15 2026 0BIDII contributors - 0.9.0-1
- Darker dark theme, new light theme, Auto/Dark/Light switch
- Service: clear codes, module resets and expert writes behind safety checks, backups and an audit log
- ECU flashing, memory writes and bus-silencing commands are never sent; Claude's connector stays read-only

* Sun Nov 15 2026 0BIDII contributors - 0.8.2-1
- Dash polish: outer-ring needles with a lit sweep, reading tiles, labeled trace axes

* Sun Nov 15 2026 0BIDII contributors - 0.8.1-1
- 0BIDII name everywhere: new app ID io.github.zerobidii.ZeroBIDII, old command aliases removed
- Says why when the app window can't open, plus a new `0bidii doctor` check

* Sun Nov 15 2026 0BIDII contributors - 0.8.0-1
- Detects the car make and model year from the VIN
- Shows your own make logo from ~/0BIDII/logos, tinted to the theme

* Sun Nov 15 2026 0BIDII contributors - 0.7.0-1
- Renamed to 0BIDII (command 0bidii; 0bidi and civic-obd still work)
- Dash can show your own car picture from ~/0BIDII/car.png

* Sun Nov 15 2026 0BIDII contributors - 0.6.0-1
- Opens in its own app window (GTK 4 + WebKitGTK); browser mode kept as an option
- New logo: flipped OBD plug frame filled with a lowercase, flat white 0bidi

* Sun Nov 15 2026 0BIDII contributors - 0.5.0-1
- Renamed to 0BiDi with a new OBD-plug logo
- Dashboard opens without the adapter; in-app Bluetooth pairing and direct connect
- Remembers the adapter and reconnects automatically

* Sun Nov 15 2026 0BIDII contributors - 0.4.2-1
- Prebuilt, Python-version-independent Fedora RPM
- Launcher never writes bytecode into the install folder
