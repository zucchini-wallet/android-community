# Reporting security issues

Keep reports private. Use GitHub's **Report a vulnerability** option if enabled for this repository. If unavailable, email x@zucchinifi.xyz with a short request for a private security contact. Send only a high-level description until a private channel is confirmed.

Include the affected version, Android version, affected feature and a minimal example using a new disposable test wallet. Omit real account identifiers, addresses, invoices, transaction links, analytics, device identifiers and raw logs. Never include recovery words, spending or viewing keys, wallet exports, keystores, access tokens, cookies, private URLs or authentication prompts. Maintainers will never ask for a recovery phrase.

Do not post details in public issues, discussions, pull requests or CI logs. Avoid testing against real accounts or moving funds. If a production credential may have escaped, notify its owner immediately so they can revoke it and investigate possible use. Removing a file in a later commit leaves the earlier copy accessible.

The latest official Android release and the public development branch are the priorities for review. This project makes no guarantee of support for arbitrary forks or older binaries.
