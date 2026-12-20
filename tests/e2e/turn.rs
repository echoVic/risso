//! TURN: a task runs to the end. The cases are in
//! `docs/testing/cases/00-turn.md`.

use crate::risso::TestEnv;
use crate::scripted_model::{ScriptedModel, Stream};

#[test]
fn turn_e_001_a_question_gets_a_streamed_answer() {
    let env = TestEnv::new();
    let model = ScriptedModel::start([Stream::new()
        .text("Hel")
        .text("lo")
        .usage(100, 10, 0)
        .finish("stop")
        .done()
        .into()]);

    let run = env.exec(&model).prompt("Say hello.").run();

    run.expect(0, "success");
    assert_eq!(run.message_text(), "Hello");
    let requests = model.finish();
    assert_eq!(requests.len(), 1, "{requests:#?}");
}
