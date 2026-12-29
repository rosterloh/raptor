# meta-raptor

An example Yocto layer for raptor's tools. It needs only OpenEmbedded-Core, on
the release named in `conf/layer.conf`.

| Recipe | Builds |
|---|---|
| `raptorctl` | the CLI and TUI client, for the target, the build host (`raptorctl-native`) and an SDK (`nativesdk-raptorctl`) |

`raptor-blacksail.conf.json` is a `bitbake-setup` configuration for building the
layer on its own.

Setup, updating for a new release and publishing from a build are covered in
[Using raptorctl from Yocto](../docs/src/guides/yocto.md).

The layer is maintained in the raptor repository. Send patches as pull requests
to <https://github.com/rosterloh/raptor>; see its [README](../README.md).
