# Unreleased

## Fixes

- When the model returns an empty reply, Risso asks once more as before; if that reply is empty too, the turn now stops with an error instead of retrying until five billed requests were sent.
