use ar_mesh::MeshData;
use glam::Vec3;
use rapier3d::prelude::*;

pub struct ArPhysicsWorld {
    pipeline: PhysicsPipeline,
    gravity: Vector,
    integration_parameters: IntegrationParameters,
    island_manager: IslandManager,
    broad_phase: DefaultBroadPhase,
    narrow_phase: NarrowPhase,
    bodies: RigidBodySet,
    colliders: ColliderSet,
    impulse_joints: ImpulseJointSet,
    multibody_joints: MultibodyJointSet,
    soft_bodies: SoftBodySet,
    ccd_solver: CCDSolver,
}

impl Default for ArPhysicsWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl ArPhysicsWorld {
    pub fn new() -> Self {
        Self {
            pipeline: PhysicsPipeline::new(),
            gravity: Vector::new(0.0, -9.81, 0.0),
            integration_parameters: IntegrationParameters::default(),
            island_manager: IslandManager::new(),
            broad_phase: DefaultBroadPhase::new(),
            narrow_phase: NarrowPhase::new(),
            bodies: RigidBodySet::new(),
            colliders: ColliderSet::new(),
            impulse_joints: ImpulseJointSet::new(),
            multibody_joints: MultibodyJointSet::new(),
            soft_bodies: SoftBodySet::new(),
            ccd_solver: CCDSolver::new(),
        }
    }

    pub fn add_ground_plane(&mut self, y: f32) -> ColliderHandle {
        let collider = ColliderBuilder::cuboid(100.0, 0.1, 100.0)
            .translation(Vector::new(0.0, y - 0.1, 0.0))
            .build();
        self.colliders.insert(collider)
    }

    pub fn add_dynamic_mesh_box(&mut self, mesh: &MeshData, pos: Vec3) -> RigidBodyHandle {
        let bb = mesh.bounds();
        let hx = ((bb.max[0] - bb.min[0]) * 0.5).max(0.05);
        let hy = ((bb.max[1] - bb.min[1]) * 0.5).max(0.05);
        let hz = ((bb.max[2] - bb.min[2]) * 0.5).max(0.05);
        let rb = RigidBodyBuilder::dynamic()
            .translation(Vector::new(pos.x, pos.y + hy, pos.z))
            .build();
        let handle = self.bodies.insert(rb);
        let col = ColliderBuilder::cuboid(hx, hy, hz).restitution(0.2).build();
        self.colliders
            .insert_with_parent(col, handle, &mut self.bodies);
        handle
    }

    pub fn step(&mut self, dt: f32) {
        self.integration_parameters.dt = dt.clamp(1.0 / 240.0, 1.0 / 15.0);
        self.pipeline.step(
            self.gravity,
            &self.integration_parameters,
            &mut self.island_manager,
            &mut self.broad_phase,
            &mut self.narrow_phase,
            &mut self.bodies,
            &mut self.colliders,
            &mut self.impulse_joints,
            &mut self.multibody_joints,
            &mut self.soft_bodies,
            &mut self.ccd_solver,
            &(),
            &(),
        );
    }

    pub fn body_position(&self, handle: RigidBodyHandle) -> Option<Vec3> {
        self.bodies.get(handle).map(|b| {
            let t = b.translation();
            Vec3::new(t.x, t.y, t.z)
        })
    }

    pub fn raycast_surface(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> Option<(Vec3, Vec3)> {
        let qp = self.broad_phase.as_query_pipeline(
            self.narrow_phase.query_dispatcher(),
            &self.bodies,
            &self.colliders,
            QueryFilter::default(),
        );
        let ray = Ray::new(
            Vector::new(origin.x, origin.y, origin.z),
            Vector::new(dir.x, dir.y, dir.z),
        );
        qp.cast_ray_and_get_normal(&ray, max_dist, true)
            .map(|(_h, hit)| {
                let pt = ray.point_at(hit.time_of_impact);
                let n = hit.normal;
                (Vec3::new(pt.x, pt.y, pt.z), Vec3::new(n.x, n.y, n.z))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gravity_drop_and_raycast_hit_ground() {
        let mut world = ArPhysicsWorld::new();
        world.add_ground_plane(0.0);
        let mesh = ar_mesh::generate_text_mesh("A", None, 0.2, 0.01, [1.0; 4]).unwrap();
        let body = world.add_dynamic_mesh_box(&mesh, Vec3::new(0.0, 2.0, 0.0));
        for _ in 0..90 {
            world.step(1.0 / 60.0);
        }
        let pos = world.body_position(body).unwrap();
        assert!(pos.y < 1.5);
        let hit = world
            .raycast_surface(Vec3::new(0.0, 3.0, 5.0), Vec3::new(0.0, -1.0, 0.0), 10.0)
            .unwrap();
        assert!(hit.0.y.abs() < 0.05);
    }
}
