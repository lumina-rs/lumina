# Buildroot/Yocto Integration

This guide covers packaging Lumina applications for embedded Linux distributions using Buildroot and Yocto.

## Buildroot

### Custom Package Definition

Create `package/lumina/lumina.mk`:

```makefile
################################################################################
#
# lumina
#
################################################################################

LUMINA_VERSION = 0.1.0
LUMINA_SITE = $(call github,user,lumina,v$(LUMINA_VERSION))
LUMINA_LICENSE = MIT OR Apache-2.0
LUMINA_LICENSE_FILES = LICENSE-MIT LICENSE-APACHE

LUMINA_DEPENDENCIES = host-rustc mesa3d libdrm libinput

# Cargo configuration
LUMINA_CARGO_MODE = release
LUMINA_CARGO_ENV = \
	CARGO_HOME=$(HOST_DIR)/share/cargo \
	CARGO_TARGET_$(call UPPERCASE,$(RUSTC_TARGET_NAME))_LINKER=$(TARGET_CC)

# Feature flags for embedded build
LUMINA_CARGO_FEATURES = embedded,gles

define LUMINA_BUILD_CMDS
	cd $(@D) && \
	$(LUMINA_CARGO_ENV) \
	$(HOST_DIR)/bin/cargo build \
		--target=$(RUSTC_TARGET_NAME) \
		--features=$(LUMINA_CARGO_FEATURES) \
		--release \
		--offline
endef

define LUMINA_INSTALL_TARGET_CMDS
	$(INSTALL) -D -m 0755 $(@D)/target/$(RUSTC_TARGET_NAME)/release/lumina_kiosk \
		$(TARGET_DIR)/usr/bin/lumina_kiosk
endef

$(eval $(generic-package))
```

### Package Config.in

Create `package/lumina/Config.in`:

```kconfig
config BR2_PACKAGE_LUMINA
	bool "lumina"
	depends on BR2_PACKAGE_HOST_RUSTC
	depends on BR2_PACKAGE_MESA3D
	select BR2_PACKAGE_LIBDRM
	select BR2_PACKAGE_LIBINPUT
	help
	  Lumina UI compositor for embedded kiosk applications.

	  Features:
	  - GPU-accelerated SDF rendering
	  - DRM/KMS direct display
	  - Touch input via evdev

	  https://github.com/lumina-rs/lumina

comment "lumina needs Rust and Mesa3D"
	depends on !BR2_PACKAGE_HOST_RUSTC || !BR2_PACKAGE_MESA3D
```

### Add to Package Menu

Edit `package/Config.in`:

```kconfig
menu "Graphic libraries and applications"
	# ... existing entries ...
	source "package/lumina/Config.in"
endmenu
```

### Systemd Service

Create `package/lumina/lumina.service`:

```ini
[Unit]
Description=Lumina Kiosk UI
After=systemd-user-sessions.service
Conflicts=getty@tty1.service

[Service]
Type=simple
ExecStart=/usr/bin/lumina_kiosk
Restart=always
RestartSec=5
User=kiosk
Group=video
StandardInput=tty
TTYPath=/dev/tty1
TTYReset=yes
TTYVHangup=yes

# Security hardening
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
```

Install the service in `lumina.mk`:

```makefile
define LUMINA_INSTALL_INIT_SYSTEMD
	$(INSTALL) -D -m 0644 $(LUMINA_PKGDIR)/lumina.service \
		$(TARGET_DIR)/usr/lib/systemd/system/lumina.service
endef
```

### Build Configuration

Example `.config` entries for a minimal kiosk system:

```kconfig
# Target
BR2_aarch64=y
BR2_cortex_a72=y

# Toolchain
BR2_TOOLCHAIN_BUILDROOT_GLIBC=y

# Graphics
BR2_PACKAGE_MESA3D=y
BR2_PACKAGE_MESA3D_GALLIUM_DRIVER_V3D=y
BR2_PACKAGE_MESA3D_OPENGL_ES=y
BR2_PACKAGE_LIBDRM=y

# Input
BR2_PACKAGE_LIBINPUT=y

# Rust
BR2_PACKAGE_HOST_RUSTC=y
BR2_PACKAGE_HOST_RUST_BIN=y

# Lumina
BR2_PACKAGE_LUMINA=y

# Init system
BR2_INIT_SYSTEMD=y
```

---

## Yocto / OpenEmbedded

### Recipe

Create `recipes-graphics/lumina/lumina_0.1.0.bb`:

```bitbake
SUMMARY = "Lumina UI Compositor"
DESCRIPTION = "High-performance GPU-accelerated UI compositor for embedded systems"
HOMEPAGE = "https://github.com/lumina-rs/lumina"
LICENSE = "MIT | Apache-2.0"
LIC_FILES_CHKSUM = "file://LICENSE-MIT;md5=... \
                    file://LICENSE-APACHE;md5=..."

SRC_URI = "git://github.com/lumina-rs/lumina.git;branch=main;protocol=https"
SRCREV = "${AUTOREV}"
S = "${WORKDIR}/git"

inherit cargo

DEPENDS = "mesa libdrm libinput"
RDEPENDS:${PN} = "mesa libdrm libinput"

# Cargo features
CARGO_FEATURES = "embedded,gles"

# Build for release
CARGO_BUILD_FLAGS = "--release --features ${CARGO_FEATURES}"

do_install() {
    install -d ${D}${bindir}
    install -m 0755 ${B}/target/${CARGO_TARGET_SUBDIR}/lumina_kiosk ${D}${bindir}/
}

# Systemd service
inherit systemd

SYSTEMD_SERVICE:${PN} = "lumina.service"
SYSTEMD_AUTO_ENABLE = "enable"

do_install:append() {
    install -d ${D}${systemd_system_unitdir}
    install -m 0644 ${S}/lumina.service ${D}${systemd_system_unitdir}/
}

FILES:${PN} += "${systemd_system_unitdir}/lumina.service"
```

### Layer Configuration

Create `conf/layer.conf`:

```bitbake
# Layer configuration for meta-lumina
BBPATH .= ":${LAYERDIR}"

BBFILES += "${LAYERDIR}/recipes-*/*/*.bb \
            ${LAYERDIR}/recipes-*/*/*.bbappend"

BBFILE_COLLECTIONS += "meta-lumina"
BBFILE_PATTERN_meta-lumina = "^${LAYERDIR}/"
LAYERDEPENDS_meta-lumina = "core meta-rust"
LAYERSERIES_COMPAT_meta-lumina = "kirkstone langdale mickledore"
```

### Machine Configuration

Example machine config for Raspberry Pi 4 (`conf/machine/raspberrypi4-lumina.conf`):

```bitbake
#@TYPE: Machine
#@NAME: Raspberry Pi 4 with Lumina
#@DESCRIPTION: Raspberry Pi 4 configured for Lumina kiosk mode

require conf/machine/raspberrypi4-64.conf

# GPU support
MACHINE_FEATURES += "vc4graphics"
DISABLE_VC4GRAPHICS = "0"

# DRM/KMS
PREFERRED_PROVIDER_virtual/egl = "mesa"
PREFERRED_PROVIDER_virtual/libgles2 = "mesa"

# Boot to console (no X11)
DISTRO_FEATURES:remove = "x11 wayland"

# Include Lumina
IMAGE_INSTALL:append = " lumina"
```

### Image Recipe

Create `recipes-core/images/lumina-kiosk-image.bb`:

```bitbake
SUMMARY = "Minimal Lumina Kiosk Image"
LICENSE = "MIT"

inherit core-image

IMAGE_FEATURES += "ssh-server-dropbear"

IMAGE_INSTALL = " \
    packagegroup-core-boot \
    kernel-modules \
    mesa \
    libdrm \
    libinput \
    lumina \
"

# Keep it minimal
IMAGE_ROOTFS_SIZE = "512000"

# Auto-login to kiosk user
EXTRA_IMAGE_FEATURES += "empty-root-password"
```

---

## Common Patterns

### Creating a Kiosk User

For both Buildroot and Yocto, create a dedicated kiosk user:

```bash
# In a post-install script or recipe
useradd -m -G video,input kiosk
```

### Auto-start on Boot

The systemd service above handles this. For SysV init:

```bash
#!/bin/sh
### BEGIN INIT INFO
# Provides:          lumina
# Required-Start:    $local_fs $remote_fs
# Required-Stop:     $local_fs $remote_fs
# Default-Start:     2 3 4 5
# Default-Stop:      0 1 6
# Description:       Lumina Kiosk UI
### END INIT INFO

case "$1" in
    start)
        chvt 1
        su - kiosk -c "/usr/bin/lumina_kiosk" &
        ;;
    stop)
        killall lumina_kiosk
        ;;
esac
```

### Touch Calibration

For resistive touchscreens, calibrate with `ts_calibrate`:

```bash
# Install tslib in your image
# Then run calibration
TSLIB_TSDEVICE=/dev/input/event0 ts_calibrate
```

### Splash Screen

Add a minimal splash screen during boot:

```bash
# In init script, before starting Lumina
fbi -T 1 -d /dev/fb0 --noverbose /usr/share/lumina/splash.png
```

---

## Testing

### QEMU Testing

Test your image in QEMU before deploying:

```bash
# Buildroot
qemu-system-aarch64 -M virt -cpu cortex-a72 \
    -kernel output/images/Image \
    -drive file=output/images/rootfs.ext4,if=virtio \
    -append "root=/dev/vda console=ttyAMA0" \
    -nographic

# Yocto
runqemu qemuarm64
```

### Hardware Testing

1. Flash the image to SD card
2. Connect HDMI and touch screen
3. Power on and verify boot
4. Check `/var/log/` for errors

---

## See Also

- [CROSS_COMPILATION.md](./CROSS_COMPILATION.md) - Manual cross-compilation
- [Phase 13 Documentation](./PHASE_13_EMBEDDED.md) - Full embedded optimization details
- [Buildroot Manual](https://buildroot.org/downloads/manual/manual.html)
- [Yocto Project Documentation](https://docs.yoctoproject.org/)
