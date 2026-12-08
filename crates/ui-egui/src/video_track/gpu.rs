//! Native GPU Y'CbCr preview processing. Decoding and timing remain in the movie worker.

use soundcraft_video::convert::{Matrix, PlaneConverter, Planes};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

pub(super) struct Gpu {
    pub name: String,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    buffers: Mutex<Option<Buffers>>,
    failed: Arc<AtomicBool>,
}

struct Buffers {
    input_len: u64,
    output_len: u64,
    input: wgpu::Buffer,
    params: wgpu::Buffer,
    output: wgpu::Buffer,
    read: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

impl Buffers {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, input_len: u64, output_len: u64) -> Self {
        use wgpu::BufferUsages as U;
        let buffer =
            |label, size, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false });
        let input = buffer("Picture planes", input_len, U::STORAGE | U::COPY_DST);
        let params = buffer("Picture geometry", 60, U::STORAGE | U::COPY_DST);
        let output = buffer("Picture RGBA", output_len, U::STORAGE | U::COPY_SRC);
        let read = buffer("Completed picture", output_len, U::MAP_READ | U::COPY_DST);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Picture conversion buffers"),
            layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: input.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: output.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: params.as_entire_binding() },
            ],
        });
        Self { input_len, output_len, input, params, output, read, bind }
    }
}

impl Gpu {
    pub(super) fn hardware() -> Result<Self, &'static str> {
        std::panic::catch_unwind(|| {
            Self::from_adapter(|kind| matches!(kind, wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::VirtualGpu))
        })
        .map_err(|_| "Picture GPU startup failed")?
    }

    #[cfg(test)]
    pub(super) fn software_test_adapter() -> Result<Self, &'static str> {
        Self::from_adapter(|kind| kind == wgpu::DeviceType::Cpu)
    }

    fn from_adapter(accept: impl Fn(wgpu::DeviceType) -> bool) -> Result<Self, &'static str> {
        let available = wgpu::Instance::enabled_backend_features();
        let backends = available & (wgpu::Backends::VULKAN | wgpu::Backends::METAL | wgpu::Backends::DX12);
        if backends.is_empty() {
            return Err("No supported picture GPU backend is installed");
        }
        let mut options = wgpu::InstanceDescriptor::new_without_display_handle();
        options.backends = backends;
        let instance = wgpu::Instance::new(options);
        let adapters = pollster::block_on(instance.enumerate_adapters(backends));
        let mut unavailable = "No compatible picture GPU is available";
        for adapter in adapters {
            let info = adapter.get_info();
            let compute = adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::COMPUTE_SHADERS);
            if accept(info.device_type) && compute {
                match Self::open(adapter, info.name) {
                    Ok(acceleration) => return Ok(acceleration),
                    Err(reason) => unavailable = reason,
                }
            }
        }
        Err(unavailable)
    }

    fn open(adapter: wgpu::Adapter, name: String) -> Result<Self, &'static str> {
        let desc = wgpu::DeviceDescriptor { label: Some("SoundCraft picture processor"), ..Default::default() };
        let (device, queue) = pollster::block_on(adapter.request_device(&desc)).map_err(|_| "The picture GPU could not be opened")?;
        let failed = Arc::new(AtomicBool::new(false));
        let uncaught = Arc::clone(&failed);
        device.on_uncaptured_error(Arc::new(move |err| {
            log::warn!("picture processor: {err}");
            uncaught.store(true, Ordering::Relaxed);
        }));
        let lost = Arc::clone(&failed);
        device.set_device_lost_callback(move |reason, message| {
            if reason == wgpu::DeviceLostReason::Unknown {
                log::warn!("picture GPU lost: {message}");
                lost.store(true, Ordering::Relaxed);
            }
        });
        let guard = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("SoundCraft planar preview"),
            source: wgpu::ShaderSource::Wgsl(include_str!("preview.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("SoundCraft YUV to RGBA"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(err) = pollster::block_on(guard.pop()) {
            log::warn!("picture shader: {err}");
            return Err("The picture conversion shader could not be created");
        }
        Ok(Self { name, device, queue, pipeline, buffers: Mutex::new(None), failed })
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    fn dispatch(&self, input: &[u8], params: &[u8], groups: (u32, u32), output_len: u64) -> Option<Vec<u8>> {
        let mut cache = self.buffers.lock().unwrap_or_else(PoisonError::into_inner);
        let input_len = input.len() as u64;
        if cache.as_ref().is_none_or(|b| (b.input_len, b.output_len) != (input_len, output_len)) {
            let layout = self.pipeline.get_bind_group_layout(0);
            *cache = Some(Buffers::new(&self.device, &layout, input_len, output_len));
        }
        let bufs = cache.as_ref()?;
        self.queue.write_buffer(&bufs.input, 0, input);
        self.queue.write_buffer(&bufs.params, 0, params);
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("Process picture") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("Convert picture"), timestamp_writes: None });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bufs.bind, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        encoder.copy_buffer_to_buffer(&bufs.output, 0, &bufs.read, 0, output_len);
        let target = self.queue.submit(Some(encoder.finish()));
        let (send, recv) = std::sync::mpsc::sync_channel(1);
        let range = bufs.read.slice(..);
        range.map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
        let done = self.device.poll(wgpu::PollType::Wait { submission_index: Some(target), timeout: Some(Duration::from_secs(1)) });
        if done.is_err() || !matches!(recv.try_recv(), Ok(Ok(()))) {
            // Use a fresh worker after timeout/driver error instead of reusing a pending map.
            self.failed.store(true, Ordering::Relaxed);
            *cache = None;
            return None;
        }
        let pixels = range.get_mapped_range().ok()?.to_vec();
        bufs.read.unmap();
        (!self.failed()).then_some(pixels)
    }
}

struct Dispatch {
    params: [u32; 15],
    groups: (u32, u32),
    input_len: usize,
    output_len: u64,
}

fn dispatch_geometry(p: &Planes<'_>, matrix: Matrix, step: usize, limits: &wgpu::Limits) -> Option<Dispatch> {
    let (width, height) = (p.width.div_ceil(step), p.height.div_ceil(step));
    if width == 0 || height == 0 {
        return None;
    }
    let (y, u, v) = (p.y.len(), p.u.len(), p.v.len());
    let input_len = y.checked_add(u)?.checked_add(v)?.max(1).checked_next_multiple_of(4)?;
    let output_len = width.checked_mul(height)?.checked_mul(4)? as u64;
    let limit = u64::from(limits.max_storage_buffer_binding_size).min(limits.max_buffer_size);
    if output_len > limit || input_len as u64 > limit {
        return None;
    }
    // Shader indexing uses u32. Account for padded strides as well as the visible raster.
    let u32_size = |n| u32::try_from(n).ok();
    let end = |cols: usize, rows: usize, stride: usize| u32_size((rows - 1).checked_mul(stride)?.checked_add(cols - 1)?);
    let (cx, cy) = (p.cx.max(1), p.cy.max(1));
    end(p.width, p.height, p.y_stride)?;
    end(p.width.div_ceil(cx), p.height.div_ceil(cy), p.uv_stride)?;
    let (width, height) = (u32_size(width)?, u32_size(height)?);
    let groups = (width.div_ceil(16), height.div_ceil(16));
    if groups.0 > limits.max_compute_workgroups_per_dimension || groups.1 > limits.max_compute_workgroups_per_dimension {
        return None;
    }
    let ([r, gb, gr, b], full) = matrix.fixed_point();
    let params = [
        width,
        height,
        u32_size(step)?,
        u32_size(p.y_stride)?,
        u32_size(p.uv_stride)?,
        u32_size(cx)?,
        u32_size(cy)?,
        u32_size(y)?,
        u32_size(u)?,
        u32_size(v)?,
        r as u32,
        gb as u32,
        gr as u32,
        b as u32,
        full as u32,
    ];
    Some(Dispatch { params, groups, input_len, output_len })
}

impl PlaneConverter for Gpu {
    fn rgba(&self, planes: &Planes<'_>, matrix: Matrix, step: usize) -> Option<Vec<u8>> {
        if self.failed() || !matches!(step, 1 | 2) {
            return None;
        }
        let geometry = dispatch_geometry(planes, matrix, step, &self.device.limits());
        let Some(geometry) = geometry else {
            // A large or unsupported raster can still be viewed in software.
            self.failed.store(true, Ordering::Relaxed);
            return None;
        };
        let mut input = Vec::with_capacity(geometry.input_len);
        input.extend_from_slice(planes.y);
        input.extend_from_slice(planes.u);
        input.extend_from_slice(planes.v);
        input.resize(geometry.input_len, 0);
        let params = geometry.params.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.dispatch(&input, &params, geometry.groups, geometry.output_len)))
            .ok()
            .flatten();
        if result.is_none() {
            self.failed.store(true, Ordering::Relaxed);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::{Gpu, Matrix, PlaneConverter, Planes, dispatch_geometry};
    use soundcraft_video::convert::planar_to_rgba;

    #[test]
    fn oversized_and_overflowing_picture_buffers_do_not_reach_the_driver() {
        let mut limits = wgpu::Limits::default();
        let picture = Planes { width: 5, height: 3, y: &[], y_stride: 8, u: &[], v: &[], uv_stride: 3, cx: 2, cy: 2 };
        let matrix = Matrix::new(true, true);
        assert!(dispatch_geometry(&picture, matrix, 1, &limits).is_some());
        limits.max_storage_buffer_binding_size = 16;
        assert!(dispatch_geometry(&picture, matrix, 1, &limits).is_none());
        assert!(dispatch_geometry(&Planes { width: usize::MAX, ..picture }, matrix, 1, &limits).is_none());
        assert!(dispatch_geometry(&Planes { y_stride: usize::MAX, ..picture }, matrix, 1, &limits).is_none());
    }

    #[test]
    #[ignore = "needs a Vulkan CPU adapter (Lavapipe) to execute WGSL"]
    fn picture_shader_matches_odd_strides_short_planes_and_all_color_matrices() {
        let gpu = Gpu::software_test_adapter().expect("install a Vulkan CPU adapter");
        let y = (0..198).map(|i| (i * 43 % 256) as u8).collect::<Vec<_>>();
        let u = (0..56).map(|i| (i * 53 % 256) as u8).collect::<Vec<_>>();
        let v = (0..41).map(|i| (i * 77 % 256) as u8).collect::<Vec<_>>();
        for (cx, cy) in [(1, 1), (2, 1), (2, 2)] {
            let p = Planes { width: 17, height: 13, y: &y, y_stride: 20, u: &u, v: &v, uv_stride: 19, cx, cy };
            for high_definition in [false, true] {
                for full_range in [false, true] {
                    let matrix = Matrix::new(high_definition, full_range);
                    let rgba = planar_to_rgba(&p, &matrix);
                    for step in [1, 2] {
                        let expected: Vec<_> = rgba
                            .chunks_exact(p.width * 4)
                            .step_by(step)
                            .flat_map(|row| row.chunks_exact(4).step_by(step).flatten().copied())
                            .collect();
                        assert_eq!(gpu.rgba(&p, matrix, step).unwrap(), expected, "{cx} {cy}, {high_definition} {full_range} step {step}");
                    }
                }
            }
        }
    }
}
