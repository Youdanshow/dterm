NAME       := dterm
VERSION    := $(shell sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -n1)
ARCH       := $(shell dpkg --print-architecture 2>/dev/null || echo amd64)
MAINTAINER ?= $(USER) <$(USER)@localhost>
PREFIX     ?= /usr/local

BIN     := target/release/$(NAME)
PKGDIR  := target/deb/$(NAME)_$(VERSION)_$(ARCH)
DEB     := target/deb/$(NAME)_$(VERSION)_$(ARCH).deb

WIN_TARGET := x86_64-pc-windows-gnu
WIN_EXE    := target/windows/$(NAME)-$(VERSION)-x86_64.exe

.PHONY: all build test deb windows install uninstall clean

all: build

build:
	cargo build --release

test:
	cargo test

# Build a .deb package: make deb && sudo apt install ./target/deb/dterm_*.deb
deb: build
	rm -rf $(PKGDIR)
	mkdir -p $(PKGDIR)/usr/bin $(PKGDIR)/usr/share/doc/$(NAME) $(PKGDIR)/DEBIAN
	cp $(BIN) $(PKGDIR)/usr/bin/$(NAME)
	chmod 755 $(PKGDIR)/usr/bin/$(NAME)
	$(BIN) --help > $(PKGDIR)/usr/share/doc/$(NAME)/README
	printf '%s\n' \
		'Package: $(NAME)' \
		'Version: $(VERSION)' \
		'Section: utils' \
		'Priority: optional' \
		'Architecture: $(ARCH)' \
		'Depends: libc6' \
		'Recommends: wl-clipboard | xclip | xsel' \
		"Installed-Size: $$(du -sk $(PKGDIR)/usr | cut -f1)" \
		'Maintainer: $(MAINTAINER)' \
		'Description: Simple terminal multiplexer with tabs and split panes' \
		' dterm runs several shells in one terminal: tabs (Ctrl+T), split panes' \
		' (Ctrl+N), Alt+Arrows to move between them, mouse selection and' \
		' Ctrl+Shift+C / Ctrl+Shift+V / Shift+Insert clipboard shortcuts.' \
		> $(PKGDIR)/DEBIAN/control
	chmod -R u=rwX,go=rX $(PKGDIR)
	dpkg-deb --root-owner-group --build $(PKGDIR) $(DEB)
	@echo "Built $(DEB)"

# Cross-compile a standalone Windows exe. Needs:
#   rustup target add $(WIN_TARGET) && sudo apt install mingw-w64
windows:
	cargo build --release --target $(WIN_TARGET)
	mkdir -p target/windows
	cp target/$(WIN_TARGET)/release/$(NAME).exe $(WIN_EXE)
	@echo "Built $(WIN_EXE)"

install: build
	mkdir -p $(DESTDIR)$(PREFIX)/bin
	cp $(BIN) $(DESTDIR)$(PREFIX)/bin/$(NAME)
	chmod 755 $(DESTDIR)$(PREFIX)/bin/$(NAME)

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/$(NAME)

clean:
	cargo clean
