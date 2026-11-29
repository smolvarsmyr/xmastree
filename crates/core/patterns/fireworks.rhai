// name: Fireworks
// description: Rockets burst inside the tree into expanding shells of colour that fade away.
// fps: 30
// duration: 20

let life = 2.2;   // seconds a burst stays visible

fn setup() {
    this.bursts = [];
    this.next = 0.0;
}

fn frame(t, dt) {
    if t >= this.next {
        this.bursts.push(#{
            x: random(-0.6, 0.6),
            y: random(-0.6, 0.6),
            z: random(0.6, HEIGHT - 0.4),
            start: t,
            color: hsv(random(), 0.85, 1.0),
        });
        this.next = t + random(0.3, 1.0);
    }
    this.bursts.retain(|b| t - b.start < life);

    clear();
    for b in this.bursts {
        let age = t - b.start;
        let fade = 1.0 - age / life;
        // ring() lights a spherical shell: centre, radius, thickness, colour.
        ring(b.x, b.y, b.z, age * 1.1, 0.18, b.color * (fade * fade));
        // A white flash at the start of each burst.
        if age < 0.25 {
            glow(b.x, b.y, b.z, 0.35, WHITE * (1.0 - age / 0.25));
        }
    }
}
