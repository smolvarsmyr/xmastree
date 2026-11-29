// name: Snowfall
// description: Snowflakes drift down through a deep blue night.
// fps: 30
// duration: 30

let flake_count = 28;
let size = 0.22;

fn new_flake(z) {
    #{ x: random(-1.0, 1.0), y: random(-1.0, 1.0), z: z, speed: random(0.2, 0.55) }
}

fn setup() {
    this.flakes = [];
    for k in 0..flake_count {
        this.flakes.push(new_flake(random(0.0, HEIGHT)));
    }
}

fn frame(t, dt) {
    fill(rgb(0, 4, 30));
    for i in 0..this.flakes.len() {
        this.flakes[i].z -= this.flakes[i].speed * dt;
        if this.flakes[i].z < -0.2 {
            this.flakes[i] = new_flake(HEIGHT + 0.2);
        }
    }
    // glow() lights every LED near a point with a soft falloff.
    for f in this.flakes {
        glow(f.x, f.y, f.z, size, WHITE);
    }
}
