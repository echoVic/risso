# Unreleased

## Fixes

- A shell command could appear completed or failed in task_list before its end notification was queued for the model. Risso now queues the notification first.

- A pipe command the model started with `bash` could hang until its deadline while reading stdin. It now receives EOF immediately. Previously `task_send_input` could send input to that program. Risso now refuses the write and tells the model to use `terminal: "pty"` for interactive input.
- On Unix, a PTY command waiting for input used to keep waiting after `task_send_input` sent `eof: true`. It now receives EOF, and Risso refuses further input.
- When a command hit its deadline while `bash` was waiting, the model saw `terminal_observed` as the return reason. It now sees `deadline_exceeded` alongside `timed_out`.
