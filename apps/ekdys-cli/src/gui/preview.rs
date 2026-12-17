//! Isolated development session. Only synthetic widget state crosses a reload.
mod administration;
pub(super) use administration::{close, command, mount};

use super::{
    ApprovalStore, CallError, Channel, Connection, Instant, Operation, Package, Path, Runtime,
    Value, WIDGET_LIFETIME, WidgetAction, WidgetSession, run_gui,
};

pub fn run_preview(worker: &Path) -> Result<(), CallError> {
    run_gui(
        Channel::stdio()?,
        worker,
        None,
        None::<std::convert::Infallible>,
        true,
    )
}

pub(super) fn allowed(operation: &Operation) -> bool {
    matches!(
        operation,
        Operation::Preview { .. }
            | Operation::PreviewCommand { .. }
            | Operation::Action(WidgetAction { device: None, .. })
            | Operation::Close { .. }
            | Operation::Shutdown {}
    )
}

impl<D: ApprovalStore> Connection<'_, D> {
    pub(super) fn preview(
        &mut self,
        sequence: u64,
        package: Package,
        reset: bool,
    ) -> Result<Value, CallError> {
        if !package.manifest().has_client_widget() {
            return Err("preview_navigation_required".into());
        }
        let mut next = Runtime::new(package, self.worker, sequence, false)?;
        next.grant(&[], Instant::now() + WIDGET_LIFETIME)?;
        let manifest = next.package.manifest();
        // Both instances have zero external grants. The previous host must
        // still authorize the handover after the candidate worker returns.
        let previous = self.active.as_ref().filter(|active| {
            let old = active.package.manifest();
            !reset
                && old.name == manifest.name
                && old.repository == manifest.repository
                && active.current().is_ok()
        });
        let state = previous.map(Runtime::preview_state).transpose()?;
        next.host
            .enable(&manifest.name)
            .map_err(|error| error.code())?;
        next.widget = Some(WidgetSession::mount_with_state(
            &next.host,
            &manifest.name,
            state,
            |input| next.evaluate(input),
        )?);
        let mut response = next.view_response()?;
        response["sequence"] = sequence.into();
        response["plugin"] = manifest.name.as_str().into();
        response["resumed"] = previous.is_some().into();
        response["lifetimeSeconds"] = next
            .deadline
            .saturating_duration_since(Instant::now())
            .as_secs()
            .into();
        // The view may fit while the complete response exceeds the pipe limit.
        crate::gui_frames::encode(&response)?;
        if let Some(active) = previous {
            active.preview_state()?;
        }
        self.active = Some(next);
        Ok(response)
    }
}

impl Runtime<'_> {
    fn preview_state(&self) -> Result<&Value, CallError> {
        self.current()?;
        let widget = self.widget.as_ref().ok_or("gui_widget_unavailable")?;
        Ok(widget.snapshot(&self.host)?.state())
    }
}
