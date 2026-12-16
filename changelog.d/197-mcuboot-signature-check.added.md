- Signing keys on software-module types
  (`/rest/v1/softwaremoduletypes/{id}/keys`, `raptorctl module type key
  add|list|rm`): with keys registered, an upload must be an MCUboot image
  signed by one (ECDSA P-256/P-384, Ed25519, RSA-2048/3072), else `400`;
  `raptorctl publish` checks before creating the module (#197)
