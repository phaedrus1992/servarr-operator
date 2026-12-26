//! The error of a failed write, which names the object in the Event.

use crate::controller::Error;

pub(crate) fn apply_error(what: String) -> impl FnOnce(kube::Error) -> Error {
    move |source| Error::Apply {
        what,
        source: Box::new(source),
    }
}

pub(crate) fn stack_apply_error(
    what: String,
) -> impl FnOnce(kube::Error) -> crate::media_stack_controller::Error {
    move |source| crate::media_stack_controller::Error::Apply {
        what,
        source: Box::new(source),
    }
}
