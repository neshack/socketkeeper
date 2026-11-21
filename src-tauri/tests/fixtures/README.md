# Test fixtures

Throwaway keys used only by the test suite. None of them protect anything.

- `id_ed25519`, `id_ed25519.pub` — generated locally with `ssh-keygen` for this repo.
- `ed25519.ppk`, `ed25519-enc.ppk`, `rsa3072.ppk`, `rsa3072-v2.ppk`,
  `rsa3072-enc-v2.ppk` — copied from the public test corpus of the
  [`ssh-key`](https://crates.io/crates/ssh-key) crate
  (`ssh-key-0.7.0-rc.12/tests/examples/`). The encrypted fixtures use the
  passphrase `123`, which is public in that crate's own tests.
