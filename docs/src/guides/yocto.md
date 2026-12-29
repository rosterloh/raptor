# Using raptorctl from Yocto

[`meta-raptor/`](https://github.com/rosterloh/raptor/tree/main/meta-raptor) is
an example layer with a recipe for [`raptorctl`](./cli.md), built from a raptor
release tag. Use it in an image, or on the build host so a build or CI job can
publish the `.swu` or `.raucb` it just made.

It targets Yocto 6.1 (blacksail) and needs only OpenEmbedded-Core. Older
releases ship a Rust below raptor's floor of 1.98.1.

The commands below run from an initialised build directory (after
`oe-init-build-env` or `bitbake-setup`). If you don't have one, start with the
next section.

## Try the layer on its own

`meta-raptor/raptor-blacksail.conf.json` is a
[`bitbake-setup`](https://docs.yoctoproject.org/bitbake/bitbake-user-manual/bitbake-user-manual-environment-setup.html)
configuration with only OpenEmbedded-Core and this layer. Use it to try the
recipe or to test a change to it. To use `raptorctl` in your own build, skip to
[Add the recipe](#add-the-recipe).

```console
$ git clone https://github.com/rosterloh/raptor
$ git clone -b 2.20 https://git.openembedded.org/bitbake
$ ./bitbake/bin/bitbake-setup init raptor/meta-raptor/raptor-blacksail.conf.json
```

It asks for a machine (`qemux86-64` or `qemuarm64`), then prints the
`init-build-env` file to source. After that, `bitbake raptorctl` works without
adding the layer, and it builds from your clone, so edits to the recipe apply
directly. The recipe still fetches raptor's source from the release tag, not
from the clone.

Pass the file by its local path: `bitbake-setup` can't find the layer if it
gets the file from a URL. The configuration follows the blacksail branches, so
two setups made at different times can differ.

## Add the recipe

Either use the layer as it is:

```console
$ git clone https://github.com/rosterloh/raptor ../raptor
$ bitbake-layers add-layer ../raptor/meta-raptor
```

Or copy the recipe into a layer of your own. For a new one:

```console
$ bitbake-layers create-layer ../meta-mine
$ git clone https://github.com/rosterloh/raptor ../raptor
$ cp -r ../raptor/meta-raptor/recipes-support ../meta-mine/
$ bitbake-layers add-layer ../meta-mine
```

Then build it:

```console
$ bitbake raptorctl            # for the target
$ bitbake raptorctl-native     # for the build host
```

To put it in an image, add this to the image recipe, or to `conf/local.conf` to
try it out:

```bitbake
IMAGE_INSTALL:append = " raptorctl"
```

The recipe recommends `ca-certificates`, which `raptorctl` needs to reach an
`https` server. An image that excludes recommended packages has to install it
itself.

## Publish from a build

Publish as a separate step after the image build, not from a recipe or a
BitBake task. BitBake writes what a task sees into its logs, signatures and
shared state, and could then skip the upload on the next build because nothing
changed.

First stage the tool and note its path. This needs no credentials:

```console
$ bitbake raptorctl-native -c addto_recipe_sysroot
$ raptorctl="$(bitbake-getvar -r raptorctl-native --value STAGING_DIR_NATIVE)/usr/bin/raptorctl"
```

Then publish, with the server and credentials taken from the environment:

```console
$ export RAPTOR_URL=https://raptor.example.com
$ export RAPTOR_TOKEN=...      # from your CI's secret store
$ "$raptorctl" publish tmp/deploy/images/qemux86-64/update.swu \
    --name rootfs --version 2.1.0 --module-type os
```

> Don't run any BitBake command while the credentials are exported, and that
> includes `oe-run-native`. Each one writes its whole environment to
> `bitbake-cookerdaemon.log` in the build directory.

`RAPTOR_TOKEN` is a JWT from your
[OIDC provider](./authentication.md#single-sign-on-oidc). Without OIDC, set
`RAPTOR_USER` and `RAPTOR_PASS` instead. In CI, give them only to the publish
step. Don't put them in `conf/local.conf`, a recipe or
`BB_ENV_PASSTHROUGH_ADDITIONS`: each of those makes them BitBake metadata.

`publish` creates the software module and the distribution set. Assigning it to
devices is a separate step; see [CLI & TUI](./cli.md#publish-and-the-two-type-vocabularies).

## Update to a new release

For raptor `<version>`, in the directory with the recipe:

1. Rename the recipe to `raptorctl_<version>.bb`.
2. Set `SRCREV` to the commit the release tag points to:

   ```console
   $ git ls-remote https://github.com/rosterloh/raptor 'refs/tags/v<version>^{}'
   ```

3. Regenerate `raptorctl-crates.inc` from the release's `Cargo.lock`:

   ```console
   $ bitbake -c update_crates raptorctl
   ```

4. Build `raptorctl` and `raptorctl-native`.

Step 3 is needed for every release, since the file lists the exact crates to
download. If the build then stops with `can't checkout from ...: you are in the
offline mode`, the workspace has gained another git dependency; the recipe
explains how it leaves out the web console's.
