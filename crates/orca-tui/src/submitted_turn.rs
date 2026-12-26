use orca_runtime::mentions;
use orca_runtime::workflow_notice::{WORKFLOW_RESULT_PROMPT, WorkflowResultNotice};

use crate::composer_images::{ComposerImageAttachment, ComposerImageState};
use crate::protocol::PendingWorkflowNotification;
use crate::surface_actions::TuiSurfaceActions;

enum SubmittedTurnKind {
    User {
        prompt: String,
        bindings: mentions::MentionBindings,
        attachments: Vec<ComposerImageAttachment>,
        resolved_images: Vec<orca_core::conversation::ImageInput>,
        /// The prompt expanded for the model, once it is: `prompt` and
        /// `bindings` stay the composer's own.
        model_prompt: Option<String>,
        /// What of the expanded prompt the person typed, when not all of it.
        typed: Option<orca_core::conversation::TypedParts>,
    },
    WorkflowNotification(PendingWorkflowNotification),
}

struct SubmittedTurnPresentation {
    task_label: Option<String>,
    backtrack_target: bool,
}

impl SubmittedTurnPresentation {
    fn user() -> Self {
        Self {
            task_label: None,
            backtrack_target: true,
        }
    }

    fn workflow_notification(id: &str) -> Self {
        Self {
            task_label: Some(workflow_notification_task_label(id)),
            backtrack_target: false,
        }
    }
}

pub(crate) struct SubmittedTurn {
    kind: SubmittedTurnKind,
    presentation: SubmittedTurnPresentation,
    queued_id: Option<u64>,
}

impl SubmittedTurn {
    pub(crate) fn user(prompt: String) -> Self {
        Self {
            kind: SubmittedTurnKind::User {
                bindings: mentions::MentionBindings::new(&prompt),
                prompt,
                attachments: Vec::new(),
                resolved_images: Vec::new(),
                model_prompt: None,
                typed: None,
            },
            presentation: SubmittedTurnPresentation::user(),
            queued_id: None,
        }
    }

    pub(crate) fn user_with_mentions(
        prompt: String,
        bindings: mentions::MentionBindings,
        attachments: Vec<ComposerImageAttachment>,
    ) -> Self {
        Self {
            kind: SubmittedTurnKind::User {
                prompt,
                bindings,
                attachments,
                resolved_images: Vec::new(),
                model_prompt: None,
                typed: None,
            },
            presentation: SubmittedTurnPresentation::user(),
            queued_id: None,
        }
    }

    pub(crate) fn queued_user_with_mentions(
        id: u64,
        prompt: String,
        bindings: mentions::MentionBindings,
        attachments: Vec<ComposerImageAttachment>,
    ) -> Self {
        Self {
            kind: SubmittedTurnKind::User {
                prompt,
                bindings,
                attachments,
                resolved_images: Vec::new(),
                model_prompt: None,
                typed: None,
            },
            presentation: SubmittedTurnPresentation::user(),
            queued_id: Some(id),
        }
    }

    pub(crate) fn workflow_notification(notification: PendingWorkflowNotification) -> Self {
        let id = notification.id.clone();
        Self {
            kind: SubmittedTurnKind::WorkflowNotification(notification),
            presentation: SubmittedTurnPresentation::workflow_notification(&id),
            queued_id: None,
        }
    }

    pub(crate) fn queued_id(&self) -> Option<u64> {
        self.queued_id
    }

    pub(crate) fn prompt(&self) -> &str {
        match &self.kind {
            SubmittedTurnKind::User {
                prompt,
                model_prompt,
                ..
            } => model_prompt.as_deref().unwrap_or(prompt),
            SubmittedTurnKind::WorkflowNotification(_) => WORKFLOW_RESULT_PROMPT,
        }
    }

    /// The person's message as the runtime queues it: the composer's own
    /// text with its bindings, read again when its turn starts.
    pub(crate) fn queue_input(&self) -> Option<orca_runtime::prompt_queue::PromptQueueInput> {
        match &self.kind {
            SubmittedTurnKind::User {
                prompt,
                bindings,
                attachments,
                ..
            } => {
                // As a typed turn sends it: the images go beside the text,
                // not as their labels in it.
                let (text, mention_bindings) =
                    ComposerImageState::submission_text_and_bindings(prompt, attachments, bindings);
                Some(orca_runtime::prompt_queue::PromptQueueInput {
                    text,
                    mention_bindings,
                    images: ComposerImageState::image_inputs(attachments),
                })
            }
            SubmittedTurnKind::WorkflowNotification(_) => None,
        }
    }

    /// What of [`Self::prompt`] the person typed, when not all of it.
    pub(crate) fn typed_parts(&self) -> Option<&orca_core::conversation::TypedParts> {
        match &self.kind {
            SubmittedTurnKind::User { typed, .. } => typed.as_ref(),
            SubmittedTurnKind::WorkflowNotification(_) => None,
        }
    }

    /// The finished workflow's result, which the runtime delivers to the
    /// conversation as a notice before the turn reads its prompt.
    pub(crate) fn workflow_result(&self) -> Option<&WorkflowResultNotice> {
        match &self.kind {
            SubmittedTurnKind::User { .. } => None,
            SubmittedTurnKind::WorkflowNotification(notification) => Some(&notification.notice),
        }
    }

    pub(crate) fn rejection_prompt(&self) -> Option<&str> {
        match &self.kind {
            SubmittedTurnKind::User { prompt, .. } => Some(prompt),
            SubmittedTurnKind::WorkflowNotification(_) => None,
        }
    }

    pub(crate) fn task_label(&self) -> Option<&str> {
        self.presentation.task_label.as_deref()
    }

    pub(crate) fn images(&self) -> &[orca_core::conversation::ImageInput] {
        match &self.kind {
            SubmittedTurnKind::User {
                resolved_images, ..
            } => resolved_images,
            SubmittedTurnKind::WorkflowNotification(_) => &[],
        }
    }

    pub(crate) fn rejection_images(&self) -> Vec<ComposerImageAttachment> {
        match &self.kind {
            SubmittedTurnKind::User { attachments, .. } => attachments.clone(),
            SubmittedTurnKind::WorkflowNotification(_) => Vec::new(),
        }
    }

    pub(crate) fn rejection_bindings(&self) -> mentions::MentionBindings {
        match &self.kind {
            SubmittedTurnKind::User { bindings, .. } => bindings.clone(),
            SubmittedTurnKind::WorkflowNotification(_) => mentions::MentionBindings::default(),
        }
    }

    pub(crate) fn is_backtrack_target(&self) -> bool {
        self.presentation.backtrack_target
    }

    pub(crate) fn prompt_for_model(
        &self,
        actions: &TuiSurfaceActions,
        cwd: &std::path::Path,
        workspace_roots: &[std::path::PathBuf],
    ) -> Result<mentions::ExpandedPrompt, String> {
        match &self.kind {
            SubmittedTurnKind::User {
                prompt,
                bindings,
                attachments,
                ..
            } => {
                let (model_prompt, model_bindings) =
                    ComposerImageState::submission_text_and_bindings(prompt, attachments, bindings);
                let mut input = actions.expand_mentions(
                    &model_prompt,
                    &model_bindings,
                    cwd,
                    workspace_roots,
                )?;
                input
                    .images
                    .extend(ComposerImageState::image_inputs(attachments));
                Ok(input)
            }
            SubmittedTurnKind::WorkflowNotification(_) => Ok(mentions::ExpandedPrompt {
                text: WORKFLOW_RESULT_PROMPT.to_owned(),
                images: Vec::new(),
                typed: None,
            }),
        }
    }

    pub(crate) fn title_seed(&self, model_prompt: &str) -> String {
        match &self.kind {
            SubmittedTurnKind::User { .. } => model_prompt.to_string(),
            SubmittedTurnKind::WorkflowNotification(_) => self
                .presentation
                .task_label
                .clone()
                .unwrap_or_else(|| model_prompt.to_string()),
        }
    }

    pub(crate) fn with_model_input(mut self, input: mentions::ExpandedPrompt) -> Self {
        self.kind = match self.kind {
            SubmittedTurnKind::User {
                prompt,
                bindings,
                attachments,
                ..
            } => SubmittedTurnKind::User {
                prompt,
                bindings,
                attachments,
                resolved_images: input.images,
                model_prompt: Some(input.text),
                typed: input.typed,
            },
            kind @ SubmittedTurnKind::WorkflowNotification(_) => kind,
        };
        self
    }
}

fn workflow_notification_task_label(id: &str) -> String {
    format!("Workflow notification {id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message queued from the composer with a pasted image holds the
    /// text without the image's label, as a typed turn sends it: the image
    /// goes beside it, and the queue and the turn label it once.
    #[test]
    fn a_queued_message_holds_its_image_label_once() {
        use orca_runtime::mentions::{MentionBinding, MentionFileKind, MentionTarget};

        let payload = crate::clipboard_image::ClipboardImagePayload {
            media_type: "image/png".to_string(),
            data: b"\x89PNG\r\n\x1a\nfixture".to_vec(),
            width: 2,
            height: 1,
            source_name: None,
        };
        let typed = "look at @shot.png ";
        let mut images = ComposerImageState::default();
        let request = images.begin_paste().unwrap();
        let (label, _, _) = images
            .complete_paste(request, typed, typed.len(), vec![payload])
            .unwrap();
        let visible = format!("{typed}{label}");
        let attachments = images.attachments_for_text(&visible);
        let bindings = mentions::MentionBindings::from_bindings(
            &visible,
            vec![MentionBinding {
                start: 8,
                end: 17,
                visible: "@shot.png".into(),
                target: MentionTarget::File {
                    root: std::env::temp_dir(),
                    path: "shot.png".into(),
                    kind: MentionFileKind::File,
                },
            }],
        );

        let input = SubmittedTurn::user_with_mentions(visible, bindings, attachments)
            .queue_input()
            .unwrap();

        assert_eq!(input.text, "look at @shot.png");
        assert_eq!(input.images.len(), 1);
        let [binding] = input.mention_bindings.bindings() else {
            panic!("the mention is lost: {:?}", input.mention_bindings);
        };
        assert_eq!(&input.text[binding.start..binding.end], "@shot.png");
        assert_eq!(
            crate::queued_input::runtime_queue_preview_text(&input),
            "look at @shot.png [Image #1]"
        );
    }
}
