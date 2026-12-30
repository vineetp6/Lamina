//! Optional collaboration hook (Requirements 7.2, 7.4).
//!
//! A [`SyncProvider`] ships executed [`CommandRecord`]s to peers and returns the records peers
//! produced. The default is [`NoSync`], so the app works with no provider present.

use crate::{deserialize_command, Command, CommandRecord, Document, Result};

/// Transport for command records. Implementations must not block for long.
pub trait SyncProvider: Send {
    /// Sends a record for a command that was just executed locally.
    fn send(&self, cmd: &CommandRecord);
    /// Returns the records received from peers since the last call.
    fn poll(&self) -> Vec<CommandRecord>;
}

/// Default provider: sends nothing and never receives anything.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoSync;

impl SyncProvider for NoSync {
    fn send(&self, _cmd: &CommandRecord) {}
    fn poll(&self) -> Vec<CommandRecord> {
        Vec::new()
    }
}

/// Connects a [`Document`] to a [`SyncProvider`].
pub struct SyncSession {
    provider: Box<dyn SyncProvider>,
}

impl Default for SyncSession {
    fn default() -> Self {
        Self { provider: Box::new(NoSync) }
    }
}

impl SyncSession {
    pub fn new(provider: Box<dyn SyncProvider>) -> Self {
        Self { provider }
    }

    /// Executes `c` on `doc` and, on success, sends its record to the provider.
    pub fn execute(&self, doc: &mut Document, c: Box<dyn Command>) -> Result<()> {
        doc.execute(c)?;
        if let Some(last) = doc.history.done().last() {
            self.provider.send(&last.serialize());
        }
        Ok(())
    }

    /// Applies records polled from the provider to `doc`. They are not sent back. Returns how
    /// many were applied. Stops at the first record that fails to decode or apply.
    pub fn apply_remote(&self, doc: &mut Document) -> Result<usize> {
        let mut applied = 0;
        for rec in self.provider.poll() {
            doc.execute(deserialize_command(&rec)?)?;
            applied += 1;
        }
        Ok(applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InsertNode, SetVisibility};
    use lamina_scene::kurbo::Size;
    use lamina_scene::Node;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Mock {
        sent: Arc<Mutex<Vec<CommandRecord>>>,
        inbox: Arc<Mutex<Vec<CommandRecord>>>,
    }

    impl SyncProvider for Mock {
        fn send(&self, cmd: &CommandRecord) {
            self.sent.lock().unwrap().push(cmd.clone());
        }
        fn poll(&self) -> Vec<CommandRecord> {
            std::mem::take(&mut *self.inbox.lock().unwrap())
        }
    }

    #[test]
    fn executed_commands_are_sent_and_polled_records_applied() {
        let mock = Mock::default();
        let session = SyncSession::new(Box::new(mock.clone()));

        let mut a = Document::new();
        let root = a.graph.root();
        let cmd = InsertNode::new(root, 0, Node::artboard("A", Size::new(10.0, 10.0)));
        session.execute(&mut a, Box::new(cmd)).unwrap();
        assert_eq!(mock.sent.lock().unwrap().len(), 1);

        // A peer replays the sent record.
        let mut b = Document::new();
        *mock.inbox.lock().unwrap() = mock.sent.lock().unwrap().clone();
        assert_eq!(session.apply_remote(&mut b).unwrap(), 1);
        assert_eq!(b.graph.len(), a.graph.len());
        // Applying remote records does not echo them back.
        assert_eq!(mock.sent.lock().unwrap().len(), 1);
        assert_eq!(session.apply_remote(&mut b).unwrap(), 0);
    }

    #[test]
    fn failed_command_is_not_sent_and_default_is_inert() {
        let mock = Mock::default();
        let session = SyncSession::new(Box::new(mock.clone()));
        let mut d = Document::new();
        let missing = lamina_scene::NodeId(9999);
        assert!(session.execute(&mut d, Box::new(SetVisibility::new(missing, false))).is_err());
        assert!(mock.sent.lock().unwrap().is_empty());

        let none = SyncSession::default();
        assert_eq!(none.apply_remote(&mut d).unwrap(), 0);
        assert!(NoSync.poll().is_empty());
    }
}
