# Security

## Reporting a problem

Please report security problems privately, through [GitHub's private vulnerability reporting](https://github.com/superbird-labs/wilco/security/advisories/new) for this repository. If you cannot use it, write to [hello@superbirdlabs.com](mailto:hello@superbirdlabs.com). Do not open a public issue. You will get an answer within a week, and credit in the release notes if you want it.

## What Wilco promises

Wilco runs AI models on your own computer. A problem that breaks one of these promises is a security problem:

- **Local only.** The address for other apps, the engine and the voice listen on `127.0.0.1`, never on another interface.
- **Locked.** The address needs the key from `wilco key`. The engine behind it has its own secret key, so nothing on the computer can go around the address.
- **Checked downloads.** Engines are checked against the sha256 GitHub publishes and models against Hugging Face's before they are used. Downloads are never run as programs and never replace a file that is already there.
- **Nothing sent.** No telemetry and no account. The only network traffic is the downloads described above.
- **Model output is text.** Nothing a model writes can run in the panel or the full app; the pages use a strict content security policy.
- **Private files.** The settings file with the key is readable only by its owner.

## Supported versions

Only the latest release gets security fixes.
