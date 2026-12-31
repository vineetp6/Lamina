//! State shared by the UX features (Req 41 to 45) and the draw path that uses it: the token
//! bound graph, live frame resize previews and token error notices.

use std::collections::BTreeMap;

use lamina_layout::NodeGeom;
use lamina_render::{graph_with_tokens, FrameStatus, PreviewOverlay, RenderError, RenderOptions, Renderer, Scene};
use lamina_scene::{NodeId, NodeKind, SceneGraph};
use lamina_system::bindings::BindingResolver;
use lamina_system::resolve::TokenError;

use super::AppCore;
use crate::dto::NotificationLevel;

#[derive(Default)]
pub(crate) struct UxState {
    /// Remembers the last good value of every bound property (Req 44.6).
    pub(crate) resolver: BindingResolver,
    /// A live resize that is shown but not committed (Req 42.4).
    pub(crate) resize_preview: Option<Vec<NodeGeom>>,
    /// Token errors already reported, so one error is not repeated every frame.
    pub(crate) reported_errors: Vec<String>,
    /// Graph copies taken to compare a main component with its earlier state (Req 43.7).
    pub(crate) diff_base: BTreeMap<NodeId, SceneGraph>,
}

/// A copy of `g` with the previewed transforms and frame sizes applied.
pub(crate) fn apply_geoms(g: &SceneGraph, geoms: &[NodeGeom]) -> SceneGraph {
    let mut out = g.clone();
    for geom in geoms {
        let Some(n) = out.get_mut(geom.id) else { continue };
        n.transform = geom.transform;
        if let (Some(s), NodeKind::Frame { size, .. }) = (geom.size, &mut n.kind) {
            *size = s;
        }
    }
    out
}

impl AppCore {
    /// Builds the scene from the token-bound graph with a live resize preview applied, and presents it.
    /// Auto-layout is solved by the builder on every frame, so edits to it need no invalidation.
    pub(super) fn render_scene(&mut self, renderer: &mut Renderer, opts: &RenderOptions, overlay: Option<&PreviewOverlay>) -> Result<FrameStatus, RenderError> {
        let scene = self.build_scene(opts, overlay);
        renderer.render(&scene)
    }

    /// Builds the viewport scene (screen space, CSS pixels) from the token-bound graph.
    pub(super) fn build_scene(&mut self, opts: &RenderOptions, overlay: Option<&PreviewOverlay>) -> Scene {
        // The model owns the graph while the token resolver reads it.
        std::mem::swap(&mut self.doc.graph, &mut self.model.model.graph);
        let real = self
            .ux
            .resize_preview
            .as_ref()
            .map(|p| apply_geoms(&self.model.model.graph, p))
            .map(|previewed| std::mem::replace(&mut self.model.model.graph, previewed));
        let (scene, errors) = {
            let (graph, errors) = graph_with_tokens(&self.model.model, &mut self.ux.resolver);
            let (scene, _) = self.builder.build(&graph, &self.viewport, opts, overlay);
            let names: Vec<(String, TokenError)> = errors
                .into_iter()
                .map(|(id, e)| (self.model.model.graph.get(id).map(|n| n.name.clone()).unwrap_or_default(), e))
                .collect();
            (scene, names)
        };
        if let Some(real) = real {
            self.model.model.graph = real;
        }
        std::mem::swap(&mut self.doc.graph, &mut self.model.model.graph);
        self.report_token_errors(errors);
        scene
    }

    /// Queues a notification for each token error that was not reported before. An error that
    /// goes away can be reported again if it returns.
    fn report_token_errors(&mut self, errors: Vec<(String, TokenError)>) {
        let now: Vec<String> = errors.iter().map(|(node, e)| format!("{node}: {e}")).collect();
        let fresh: Vec<String> = now.iter().filter(|m| !self.ux.reported_errors.contains(m)).cloned().collect();
        self.ux.reported_errors = now;
        for m in fresh {
            self.notice(NotificationLevel::Error, format!("Token error, previous value kept. {m}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_binding_is_reported_once() {
        let mut c = AppCore::new();
        let errors = vec![("Box".to_string(), TokenError { path: "color.a".into(), kind: lamina_system::resolve::TokenErrorKind::MissingTarget("color.b".into()) })];
        c.report_token_errors(errors.clone());
        c.report_token_errors(errors.clone());
        let n = c.take_events().iter().filter(|e| matches!(e, crate::events::BridgeEvent::Notification(NotificationLevel::Error, _))).count();
        assert_eq!(n, 1);
        c.report_token_errors(Vec::new());
        c.report_token_errors(errors);
        let n = c.take_events().iter().filter(|e| matches!(e, crate::events::BridgeEvent::Notification(NotificationLevel::Error, _))).count();
        assert_eq!(n, 1);
    }
}
