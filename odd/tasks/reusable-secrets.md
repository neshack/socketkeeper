# Reusable secrets

Objective: named, reusable secrets stored encrypted in the vault, manageable
from their own screen, and selectable from the bridge secret-approval dialog
so the app injects them into the SSH channel without the agent ever seeing
them.
Branch: `feat/windows-russh-transport` (continues the current feature line).
Delivery: `ask-on-risk`; forecast well over ~400 authored lines. Test
runners: `cargo test` (both manifests), `npm run build`, `npm run lint`.

## Specs

- S1: The vault stores reusable secrets as records with a UUID id, a
  non-empty label, the secret value and a creation timestamp. The value is
  sealed inside the vault like every other stored secret and never crosses
  the IPC boundary: `list_secrets` returns only `{ id, label, createdAt }`
  (camelCase).
- S2: IPC commands `list_secrets()`, `save_secret(label, value)` (returns
  the summary), `delete_secret(id)`. Empty or whitespace-only label/value is
  refused. Errors never interpolate the value. All require an unlocked
  vault.
- S3: The approval dialog offers, in addition to the profile password and
  a one-time value, a dropdown of stored secret labels. Answering with
  `action="approve"`, `source="stored-secret"` and `value=<secret id>`
  makes the backend read that secret from the vault and write it into the
  SSH channel; it is never returned to the UI, the agent, argv, logs,
  registry or any error text. A stale id fails secret-free and leaves the
  request pending for a retry.
- S4: A «Secretos» section in the rail lists label and date, offers
  «Nuevo secreto» (label + password-type value) and delete with
  confirmation. Values are never displayed after saving.
- S5: Secrets are held in `Zeroizing` memory, never logged, and the vault
  lock clears them from the UI immediately.
- S6: A locked vault refuses listing/saving/deleting; the approval dialog
  then falls back to the two existing sources without failing.
- S7: Backward compatibility: a vault file written before this feature
  deserializes with an empty secret list (`serde(default)`) and is
  re-saved with the field on the next mutation. Existing vault tests stay
  green, including the never-plaintext-on-disk test extended to a secret.

## Tasks

- T1 Backend (S1, S2, S3, S5, S6, S7): vault model field, commands,
  gate source `stored-secret`, tests. Route: delegated (parallel unit A).
  Status: done (123 lib + 16 bin green).
- T2 Frontend (S3, S4, S5, S6): rail section, new-secret dialog, gate
  dropdown, api/types/i18n/mock/styles. Route: delegated (parallel unit B).
  Status: pending.
- T3 Seam check and independent verification (Risk items 1-2: stored data
  format and secrets). Route: inline + verifier. Status: done. Verifier
  found no blockers (S1, S3-S7 met, S2 partial); its two real deviations
  were closed inline: the backend now refuses a whitespace-only value like
  the UI and the mock (a value with spaces is still stored verbatim), and
  SecretRecord's Debug output redacts the value. 123 lib + 16 bin green.
- T4 Live validation with Contabo 2: sudo prompt chooses a stored secret.
  Route: inline (user unlocks vault). Status: done. A stored secret approved
  in the dialog let `sudo id` reach `uid=0(root)` through the bridge. The
  one "Sorry, try again." line came from the test harness pre-sending
  `exit` into the tty buffer (sudo consumed it as a first password), not
  from the gate; the following prompt was withheld and the stored secret
  was accepted.

## Log

- L1 (2026-12-10) User request, verbatim: "No veo la forma de añadir claves,
  contraseñas o secretos, quizás valga la pena una pantalla dedicada a eso".
  Scope question answered by the user, verbatim: "secretos reutilizables".
- L2 (2026-12-10) Current state verified before designing: the vault holds
  profiles, keys and one password per profile (`vault.rs` VaultStore);
  there is no reusable-secret store and the approval dialog only offers
  the profile password or a typed value.
