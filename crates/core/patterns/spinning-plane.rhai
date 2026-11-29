// name: Spinning plane
// description: A tilted plane spins through the tree and splits it into two colours.
// fps: 30
// duration: 6

let rpm = 20.0;              // rotations per minute
let tilt = 0.8;              // steepness of the plane
let above = rgb(0, 220, 255);
let below = rgb(255, 160, 0);

fn pixel(led, t) {
    let angle = t * rpm / 60.0 * TAU;
    // Signed distance of the LED along the (rotating) horizontal direction.
    let side = led.x * angle.cos() + led.y * angle.sin();
    let height = led.z - HEIGHT / 2.0;
    if height > side * tilt * 2.0 { above } else { below }
}
