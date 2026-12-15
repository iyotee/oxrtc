//! The acknowledgements the two ends owe each other.
//!
//! Each end tells the other a window (Window Acknowledgement Size) and expects
//! an Acknowledgement, the count of bytes received so far, each time that many
//! more arrived. Some peers stop sending when none comes.

use crate::message::{Control, UserControl};

/// The bookkeeping of one connection's flow control.
#[derive(Debug, Default)]
pub struct Flow {
    /// The peer's window: acknowledge each time this many bytes arrived. 0
    /// until it says one.
    window: u32,
    /// Every byte received, wrapping as the wire's field does.
    received: u32,
    /// Bytes received since the last acknowledgement.
    unacknowledged: u64,
    /// The window we last announced.
    announced: u32,
}

impl Flow {
    /// Counts `bytes` read from the peer, and the acknowledgement they call
    /// for: one at most, however many windows they cover.
    pub fn received(&mut self, bytes: usize) -> Option<Control> {
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        // The wire's counter is the low 32 bits of the total.
        self.received = self.received.wrapping_add(u32::try_from(bytes & u64::from(u32::MAX)).unwrap_or(0));
        self.unacknowledged = self.unacknowledged.saturating_add(bytes);
        if self.window == 0 || self.unacknowledged < u64::from(self.window) {
            return None;
        }
        self.unacknowledged = 0;
        Some(Control::Acknowledgement(self.received))
    }

    /// The Window Acknowledgement Size to send, remembered so that a peer's
    /// Set Peer Bandwidth of the same size is not answered.
    pub fn announce(&mut self, window: u32) -> Control {
        self.announced = window;
        Control::WindowAckSize(window)
    }

    /// What a control message from the peer calls for: its window is
    /// remembered, a Set Peer Bandwidth of another size than ours is answered
    /// with a Window Acknowledgement Size, a ping with its answer.
    pub fn on_control(&mut self, control: &Control) -> Option<Control> {
        match control {
            Control::WindowAckSize(window) => {
                self.window = *window;
                None
            }
            Control::SetPeerBandwidth { size, .. } if *size != self.announced => Some(self.announce(*size)),
            Control::UserControl(UserControl::PingRequest(value)) => {
                Some(Control::UserControl(UserControl::PingResponse(*value)))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::LimitType;

    #[test]
    fn an_acknowledgement_each_window_with_the_running_count() {
        let mut flow = Flow::default();
        assert_eq!(flow.received(10_000), None, "no window announced yet");
        assert_eq!(flow.on_control(&Control::WindowAckSize(5000)), None);
        // What came before the window counts toward the first one.
        assert_eq!(flow.received(1), Some(Control::Acknowledgement(10_001)));
        assert_eq!(flow.received(4999), None);
        assert_eq!(flow.received(1), Some(Control::Acknowledgement(15_001)));
        // Several windows in one read: one acknowledgement.
        assert_eq!(flow.received(50_000), Some(Control::Acknowledgement(65_001)));
    }

    #[test]
    fn the_count_wraps_at_32_bits() {
        let mut flow = Flow::default();
        flow.on_control(&Control::WindowAckSize(1));
        assert_eq!(flow.received(u32::MAX as usize), Some(Control::Acknowledgement(u32::MAX)));
        assert_eq!(flow.received(3), Some(Control::Acknowledgement(2)));
    }

    #[test]
    fn a_window_of_zero_asks_for_nothing() {
        let mut flow = Flow::default();
        flow.on_control(&Control::WindowAckSize(0));
        assert_eq!(flow.received(1 << 30), None);
    }

    #[test]
    fn peer_bandwidth_and_pings_are_answered() {
        let mut flow = Flow::default();
        assert_eq!(flow.announce(2_500_000), Control::WindowAckSize(2_500_000));
        let same = Control::SetPeerBandwidth { size: 2_500_000, limit: LimitType::Dynamic };
        assert_eq!(flow.on_control(&same), None);
        let other = Control::SetPeerBandwidth { size: 5_000_000, limit: LimitType::Hard };
        assert_eq!(flow.on_control(&other), Some(Control::WindowAckSize(5_000_000)));
        assert_eq!(flow.on_control(&other), None, "once");
        let ping = Control::UserControl(UserControl::PingRequest(9));
        assert_eq!(flow.on_control(&ping), Some(Control::UserControl(UserControl::PingResponse(9))));
        assert_eq!(flow.on_control(&Control::Acknowledgement(1)), None);
    }
}
