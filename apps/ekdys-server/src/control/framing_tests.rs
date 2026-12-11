use super::{ControlInput, ControlRead, InputSource};
use std::{
    cell::Cell,
    io,
    sync::atomic::{AtomicBool, Ordering},
};

struct Input<'a> {
    bytes: Cell<&'a [u8]>,
    exited_during_read: &'a AtomicBool,
}

impl InputSource for Input<'_> {
    type Owner<'a> = &'a AtomicBool;

    #[cfg(feature = "sqlcipher")]
    fn require_secret_source(&self) -> Result<(), &'static str> {
        Err("storage_root_requires_pipe")
    }

    fn owner_exited(&self, owners: &[Self::Owner<'_>]) -> io::Result<bool> {
        Ok(owners.iter().any(|owner| owner.load(Ordering::Relaxed)))
    }

    fn read(&self, output: &mut [u8], _: &[Self::Owner<'_>]) -> io::Result<Option<usize>> {
        // Small fragments exercise reads that do not align with line or binary boundaries.
        let bytes = self.bytes.get();
        let count = output.len().min(bytes.len()).min(7);
        output[..count].copy_from_slice(&bytes[..count]);
        self.bytes.set(&bytes[count..]);
        self.exited_during_read.store(true, Ordering::Relaxed);
        Ok(Some(count))
    }
}

#[test]
fn framed_control_preserves_order_and_discards_input_from_exited_owners() {
    let exited = AtomicBool::new(false);
    let mut input = ControlInput::new(Input {
        bytes: Cell::new(b"open\n\x00\n\xffmetrics\n"),
        exited_during_read: &exited,
    });
    assert_eq!(input.read_line(&[]), Ok(ControlRead::Line("open".into())));
    assert_eq!(
        *input.read_secret_frame::<3>(&[]).unwrap().unwrap(),
        [0, 10, 255]
    );
    assert_eq!(
        input.read_line(&[]),
        Ok(ControlRead::Line("metrics".into()))
    );
    assert_eq!(input.read_line(&[]), Ok(ControlRead::Eof));

    exited.store(false, Ordering::Relaxed);
    let mut input = ControlInput::new(Input {
        bytes: Cell::new(b"wait\n"),
        exited_during_read: &exited,
    });
    assert!(input.read_secret_frame::<4>(&[&exited]).unwrap().is_none());
    assert_eq!(input.read_line(&[&exited]), Ok(ControlRead::OwnerExited));
    input.clear_buffer();
    assert!(input.buffered.iter().all(|&byte| byte == 0));
}
