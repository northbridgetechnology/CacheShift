# Contributing

Start with read-only discovery. Use synthetic fixtures, temporary directories, mocked devices and disposable real test prefixes. Never commit account identifiers, system logs, Steam user configs, credentials or real private paths.

Keep UI and CLI operations in shared core; add unit/integration and failure-injection tests for every mutating operation. Record architectural changes in docs/DECISIONS.md. Review tests and safety gates before touching a real Steam library.
