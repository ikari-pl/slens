//! The weave pass on the GPU.

use crate::weave::Eye;
use slens_core::calibration::{Map, Optics};
use std::time::Duration;

/// What to draw, changeable every frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub eye: Eye,
    pub pitch: f64,
    pub slant: f64,
    pub offset: f64,
    pub pattern: u32,
    pub swap: bool,
    /// Added to predicted eye positions.
    pub nudge: Eye,
    /// From drawing a frame to seeing it.
    pub delay: Duration,
    /// Vernier strip, 0 to 14, for pattern 4.
    pub cell: u32,
}

impl Frame {
    pub fn new(optics: &Optics, eye: Eye) -> Self {
        Self {
            eye,
            pitch: optics.lens.pitch,
            slant: optics.lens.slant,
            offset: 0.0,
            pattern: 0,
            swap: false,
            nudge: Eye {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            // A refresh until it is on screen, half of one to draw it, and the panel.
            delay: Duration::from_millis(30),
            cell: 0,
        }
    }
}

pub(crate) struct Renderer {
    pipeline: wgpu::RenderPipeline,
    group: wgpu::BindGroup,
    params: wgpu::Buffer,
    lens: slens_core::calibration::Lens,
}

impl Renderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        optics: &Optics,
        entry_point: &str,
    ) -> Self {
        let module = device.create_shader_module(wgpu::include_wgsl!("weave.wgsl"));
        let stage = wgpu::PipelineCompilationOptions::default;
        // Written out because `fs_phase` does not use everything the automatic layout needs.
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("weave"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: stage(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(entry_point),
                compilation_options: stage(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (a, b) = (
            upload(device, queue, &optics.phase_map),
            upload(device, queue, &optics.angle_map),
        );
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&a),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&b),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        Self {
            pipeline,
            group,
            params,
            lens: optics.lens,
        }
    }

    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        frame: &Frame,
    ) -> wgpu::CommandBuffer {
        let px = self.lens.pixel_cm;
        let f = |v: f64| (v as f32).to_le_bytes();
        let params: Vec<u8> = [
            f(frame.eye.x / px),
            f(frame.eye.y / px),
            f(frame.eye.z / px),
            f(frame.pitch),
            f(frame.slant),
            f(self.lens.spacing_cm / px),
            f(self.lens.index),
            f(frame.offset),
            frame.pattern.to_le_bytes(),
            u32::from(frame.swap).to_le_bytes(),
            f(px),
            frame.cell.to_le_bytes(),
        ]
        .concat();
        queue.write_buffer(&self.params, 0, &params);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.finish()
    }
}

fn upload(device: &wgpu::Device, queue: &wgpu::Queue, map: &Map) -> wgpu::TextureView {
    let size = wgpu::Extent3d {
        width: map.width,
        height: map.height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        &map.pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(map.width),
            rows_per_image: None,
        },
        size,
    );
    texture.create_view(&Default::default())
}

pub(crate) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weave::{PANEL, phase};

    /// The shader and `weave.rs` must agree everywhere, with uneven maps.
    #[test]
    fn shader_phase_matches_cpu() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            assert!(std::env::var_os("CI").is_none(), "CI needs a GPU adapter");
            eprintln!("no GPU adapter, skipped");
            return;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).unwrap();

        let mut optics = Optics::nominal();
        let (w, h) = (96, 54);
        let map = |f: fn(u32, u32) -> u32| Map {
            width: w,
            height: h,
            pixels: (0..w * h).map(|i| f(i % w, i / w) as u8).collect(),
        };
        optics.phase_map = map(|x, y| 100 + x + y / 2);
        optics.angle_map = map(|x, y| 120 + x / 8 + y / 6);
        let eye = Eye {
            x: 7.0,
            y: -4.0,
            z: 63.0,
        };
        let format = wgpu::TextureFormat::Rgba32Float;
        let renderer = Renderer::new(&device, &queue, format, &optics, "fs_phase");
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: PANEL.0,
                height: PANEL.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let drawn = renderer.draw(&device, &queue, &view, &Frame::new(&optics, eye));
        queue.submit([drawn]);

        let row = u64::from(PANEL.0) * 16;
        for y in [0, 1, 777, 1080, 2159] {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: row,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            let mut source = target.as_image_copy();
            source.origin.y = y;
            encoder.copy_texture_to_buffer(
                source,
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row as u32),
                        rows_per_image: None,
                    },
                },
                wgpu::Extent3d {
                    width: PANEL.0,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit([encoder.finish()]);
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let data = buffer.slice(..).get_mapped_range().unwrap().to_vec();
            for x in (0..PANEL.0).step_by(13).chain([PANEL.0 - 1]) {
                for c in 0..3 {
                    let at = (x * 16 + c * 4) as usize;
                    let gpu = f32::from_le_bytes(data[at..at + 4].try_into().unwrap());
                    let cpu = phase(&optics, eye, x, y, c);
                    assert!(
                        (f64::from(gpu) - cpu).abs() < 0.002,
                        "pixel {x},{y} channel {c}: {gpu} vs {cpu}"
                    );
                }
            }
        }
    }

    /// What each eye sees through the lens on the white/black pattern: the left eye white,
    /// the right eye black, and the other way round when swapped. A viewer at `e` sees the
    /// subpixels whose phase from there is `BETWEEN_EYES`, -0.25.
    #[test]
    fn each_eye_gets_its_own_view() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            assert!(std::env::var_os("CI").is_none(), "CI needs a GPU adapter");
            eprintln!("no GPU adapter, skipped");
            return;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let optics = Optics::nominal();
        let eye = Eye {
            x: 2.0,
            y: 3.0,
            z: 64.0,
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let renderer = Renderer::new(&device, &queue, format, &optics, "fs");
        let size = wgpu::Extent3d {
            width: PANEL.0,
            height: PANEL.1,
            depth_or_array_layers: 1,
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let row = PANEL.0 * 4;
        for swap in [false, true] {
            let mut frame = Frame::new(&optics, eye);
            frame.pattern = 1;
            frame.swap = swap;
            let drawn = renderer.draw(&device, &queue, &view, &frame);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: u64::from(row) * u64::from(PANEL.1),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row),
                        rows_per_image: None,
                    },
                },
                size,
            );
            queue.submit([drawn, encoder.finish()]);
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, |r| r.unwrap());
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let data = buffer.slice(..).get_mapped_range().unwrap().to_vec();
            for (side, white) in [(-3.25, !swap), (3.25, swap)] {
                let at = Eye {
                    x: eye.x + side,
                    ..eye
                };
                let mut seen = 0;
                for y in (0..PANEL.1).step_by(97) {
                    for x in (0..PANEL.0).step_by(3) {
                        for c in 0..3 {
                            let p = phase(&optics, at, x, y, c) + 0.25;
                            if (p - p.round()).abs() < 0.04 {
                                let v = data[(y * row + x * 4 + c) as usize];
                                assert_eq!(v > 127, white, "{side} {x},{y},{c}: {v}");
                                assert!(!(30..=225).contains(&v), "{side} {x},{y},{c}: {v}");
                                seen += 1;
                            }
                        }
                    }
                }
                assert!(seen > 1000);
            }
        }
    }
}
