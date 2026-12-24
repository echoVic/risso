# Unreleased

Background turns keep their replies in the conversation.

## Changes

- Replies from turns moved to the background with `Ctrl+B` appear in the terminal and are included in the model's next turn.

## Compatibility

Conversations saved in this version can still be opened in v0.6.5 and v0.6.6.

## Verification

- The terminal regression test shows the `Ctrl+B` reply once. Runtime tests cover the next model request, the saved transcript, and recovery after a cold restart.
- All 148 CLI contracts passed. The terminal suite passed 104 of 106 tests. Its two failures also reproduced on the base commit.
