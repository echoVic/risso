# Unreleased

Risso improves recovery of recorded conversations after a crash.

## Changes

- Reopening a conversation finishes a valid interrupted commit and discards an invalid unfinished batch. If writing the commit fails, Risso reports the error and keeps the batch for the next open. Risso repairs a partial final record before appending new records.

## Compatibility

## Verification
