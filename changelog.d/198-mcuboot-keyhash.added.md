- Opt-in `[artifacts] inspect_mcuboot`: a signed MCUboot artifact records its
  signing-key hash and image version as module metadata (`mcuboot.keyhash`,
  `mcuboot.version`), shown by the new `raptorctl module get`, `ds get` and the
  console (#198)
