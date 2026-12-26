use crate::{
    core::{Error, dealer::protocol::SetQueueCommand},
    state::{
        ConnectState, StateError,
        context::{ContextType, ResetContext},
        provider::IsProvider,
    },
};
use protobuf::MessageField;

impl ConnectState {
    pub fn handle_shuffle(&mut self, shuffle: bool) -> Result<(), Error> {
        self.validate_shuffle_allowed()?;
        self.set_shuffle(shuffle);

        if self.get_context(ContextType::Default).is_err() {
            return Ok(());
        }

        if shuffle {
            return self.shuffle_new();
        }

        self.reset_context(ResetContext::DefaultIndex);

        if self.current_track(MessageField::is_none) {
            return Ok(());
        }

        self.go_on_in_list()
    }

    pub fn handle_set_queue(&mut self, set_queue: SetQueueCommand) {
        self.set_next_tracks(set_queue.next_tracks);
        self.set_prev_tracks(set_queue.prev_tracks);
        self.update_queue_revision();
    }

    pub fn handle_set_repeat_context(&mut self, repeat: bool) -> Result<(), Error> {
        if self.current_track(|t| t.is_autoplay()) {
            return Err(StateError::CurrentlyDisallowed {
                action: "repeat",
                reason: "autoplay".to_string(),
            })?;
        }

        self.set_repeat_context(repeat);

        if self.get_context(ContextType::Default).is_err() {
            return Ok(());
        }

        // the rest of this round stays as it is, what follows it is another thing now
        self.end_with_list()?;
        self.fill_up_next_tracks()
    }
}
