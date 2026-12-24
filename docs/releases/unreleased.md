# Unreleased

Background turns keep their replies in the conversation.

## Changes

- Replies from turns moved to the background with `Ctrl+B` appear in the terminal and are included in the model's next turn.

## Compatibility

Conversations saved in this version can still be opened in v0.6.5 and v0.6.6.

## Verification

- The terminal regression test shows the `Ctrl+B` reply once. Runtime tests cover the next model request, the saved transcript, and recovery after a cold restart.
- Terminal tests cover reply order, scrollback position, and foreground plan approval alongside background work. ACP, attach, and serve tests cover live delivery and saved replay.
