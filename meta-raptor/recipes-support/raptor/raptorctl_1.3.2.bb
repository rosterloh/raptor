SUMMARY = "Command-line client and TUI for the raptor OTA update server"
HOMEPAGE = "https://github.com/rosterloh/raptor"
LICENSE = "MIT"
LIC_FILES_CHKSUM = "file://LICENSE;md5=5b19af4f8139b925e017a94981e98902"

SRC_URI = "git://github.com/rosterloh/raptor.git;protocol=https;branch=main;tag=v${PV}"
SRCREV = "21f7a0977134df89415a75c99836f9d45de6cab7"

inherit cargo cargo-update-recipe-crates

require ${BPN}-crates.inc

# Build this workspace member only.
CARGO_BUILD_FLAGS += "-p raptor-cli"

# cargo resolves the whole workspace, and raptor-ui (the web console) has git
# dependencies that can't be loaded offline. Drop it, then prune Cargo.lock to
# match: --frozen refuses a stale one. The remaining versions stay as locked.
do_configure:append() {
    sed -i 's/"raptor-ui", *//' ${S}/Cargo.toml
    cargo update --workspace --offline --manifest-path ${S}/Cargo.toml
}

# https servers are verified against the system's CA store.
RRECOMMENDS:${PN}:append:class-target = " ca-certificates"

BBCLASSEXTEND = "native nativesdk"
