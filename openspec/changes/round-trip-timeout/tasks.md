# Tasks

## 1. Timeout

- [x] 1.1 Default 15 s, `AGENTS_BRIDGE_ROUND_TRIP_MS`; verify with a unit test of `Config::from_env` and the existing exchange tests (which set a short value)

## 2. Session ids

- [x] 2.1 `s<pid>-<n>`; verify with a unit test of the id format

## 3. Documentation

- [x] 3.1 Update SPEC 8.2, 10.1, 12 and the README; verify `openspec validate round-trip-timeout --strict`
