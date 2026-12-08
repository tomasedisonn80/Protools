# Automate the renderer bed and object switch

1. Open **Window → Renderer** and choose **Create Renderer Inputs**.
2. Select one mono or stereo track and assign a matching **Renderer Object Output**.
3. Place the Edit selection at the switch position. In **Bed/Object Automation**, choose **Write Bed Switch** or **Write Object Switch**. The section lists the exact sample positions. You can replace an existing point at the same position or remove it with **Remove Switch at Edit Position**.

A track with points starts on the renderer bed until its first switch. Each switch then holds its destination until the next point. The audio stays on one of the two direct renderer outputs at a time. Other sends remain separate. With no points, with track automation off, or while global automation is suspended, the track uses its regular output. Removing or changing a renderer input does not delete saved points. Standard Undo restores the previous lane.

The switch controls the live mixer and renders of its buses. It does not rewrite ADM program metadata or send audio over the renderer control connection.

## Linux verification

The local fixture captures both addressed renderer input buses in the same mixer call. It authors changes through the Renderer controls at samples 137 and 389, inside differently sized render blocks. Each input is compared sample by sample with its unswitched reference, including the exact boundary and a fresh locate into the object segment. The fixture uses an original generated ramp. No external renderer hardware is claimed.

```sh
cargo test --locked -p soundcraft-ui-egui --lib renderer_switch_points
cargo test --locked -p soundcraft-engine --lib renderer_switch_lane
```
