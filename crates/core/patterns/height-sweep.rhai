// name: Height sweep
// description: A bright band sweeps up and down. Handy for checking that the scanned heights look right.
// fps: 30
// duration: 8

fn pixel(led, t) {
    let pos = triangle(t * 0.25) * HEIGHT;
    let d = (led.z - pos).abs();
    if d < 0.15 { WHITE } else { rgb(0, 0, 20) }
}
