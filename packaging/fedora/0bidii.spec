%global app_id io.github.zerobidii.ZeroBIDII

Name:           0bidii
Version:        0.10.0
Release:        1%{?dist}
Summary:        OBD-II live data, logging and safety-checked service tools for a Civic Si

License:        MIT
Source0:        %{name}-%{version}.tar.gz

BuildArch:      noarch
BuildRequires:  python3-devel
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib

# Runtime deps (pyserial, rich, mcp) are generated from pyproject.toml.
# bluetoothctl powers the in-app pairing mode
Requires:       python3-gobject
Requires:       gtk4
Requires:       webkitgtk6.0
Recommends:     bluez
Recommends:     python3-qrcode
Suggests:       bluez-deprecated

Obsoletes:      civic-obd < 0.5.0
Provides:       civic-obd = %{version}-%{release}
Obsoletes:      0bidi < 0.7.0
Provides:       0bidi = %{version}-%{release}

%description
0BIDII: live gauges (browser and terminal), in-app Bluetooth pairing, CSV drive logging, trouble codes and a
Claude Desktop connector for a 2023 Honda Civic Si, using an ELM327 adapter
such as the Veepeak OBDCheck BLE. Read-only by default. Clearing codes, module resets and expert writes need the car
stopped, engine off, battery 12 V+ and a typed confirmation; ECU flashing is never sent.

%prep
%autosetup -n %{name}-%{version}

%generate_buildrequires
%pyproject_buildrequires -x test

%build
%pyproject_wheel

%install
%pyproject_install
%pyproject_save_files -l zerobidii

install -Dpm 0755 packaging/fedora/0bidii-launch %{buildroot}%{_bindir}/0bidii-launch
desktop-file-install --dir=%{buildroot}%{_datadir}/applications \
    packaging/flatpak/%{app_id}.desktop
install -Dpm 0644 packaging/flatpak/%{app_id}.metainfo.xml \
    %{buildroot}%{_metainfodir}/%{app_id}.metainfo.xml
install -Dpm 0644 packaging/flatpak/%{app_id}.svg \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/%{app_id}.svg

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/%{app_id}.desktop
appstream-util validate-relax --nonet %{buildroot}%{_metainfodir}/%{app_id}.metainfo.xml
%pyproject_check_import
export OBIDI_HOME=$(mktemp -d)
%pytest -v tests

%files -f %{pyproject_files}
%doc README.md
%{_bindir}/0bidii
%{_bindir}/0bidii-launch
%{_datadir}/applications/%{app_id}.desktop
%{_metainfodir}/%{app_id}.metainfo.xml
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
- Own app window (GTK 4 + WebKitGTK), browser mode kept; new flat white logo

* Sun Nov 15 2026 0BIDII contributors - 0.5.0-1
- Renamed to 0BiDi with a new OBD-plug logo; offline-first dashboard with Bluetooth pairing

* Sun Nov 15 2026 0BIDII contributors - 0.4.2-1
- Claude setup points at the civic-obd launcher when packaged

* Sun Nov 15 2026 0BIDII contributors - 0.4.1-1
- Fedora package: terminal cluster dash, browser cluster dash, logging,
  discovery and Claude connector
