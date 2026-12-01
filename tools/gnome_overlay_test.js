import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as Scripting from 'resource:///org/gnome/shell/ui/scripting.js';

Gio._promisify(Shell.Screenshot.prototype, 'pick_color');
Gio._promisify(Gio.Subprocess.prototype, 'wait_async', 'wait_finish');

export const METRICS = {};

function check(condition, message) {
    if (!condition)
        throw new Error(message);
}

async function waitFor(predicate, message) {
    for (let attempt = 0; attempt < 150; attempt++) {
        if (predicate())
            return;
        await Scripting.sleep(50);
    }
    throw new Error(message);
}

async function colorAt(x, y) {
    const [color] = await new Shell.Screenshot().pick_color(x, y);
    return [color.get_red(), color.get_green(), color.get_blue()];
}

function matchingGeometry(game, overlay) {
    const expected = game.get_client_content_rect();
    const actual = overlay.get_frame_rect();
    return actual.x === expected.x && actual.y === expected.y
        && actual.width === expected.width && actual.height === expected.height;
}

export async function run() {
    Main.overview.hide();
    await waitFor(() => Main.extensionManager.lookup('deadlocked-overlay@deadlocked.local')?.stateObj,
        'extension did not load');
    check(Main.extensionManager.lookup('deadlocked-overlay@deadlocked.local').stateObj.GetVersion() === 2,
        'extension version handshake is outdated');
    await Scripting.createTestWindow({width: 640, height: 360});
    await Scripting.waitTestWindows();
    const game = global.get_window_actors().map(actor => actor.meta_window)
        .find(window => window.get_wm_class() === 'org.gnome.Shell.PerfHelper');
    check(game, 'test game window not found');
    // The test helper supplies an ordinary native Wayland game surface.
    game.get_wm_class = () => 'cs2';
    game.make_fullscreen();
    game.activate(global.get_current_time());
    await waitFor(() => game.get_client_content_rect().height === 720, 'game did not become fullscreen');
    await Scripting.sleep(200);
    const background = await colorAt(600, 400);
    check(background.some(channel => channel > 0.1), 'test background is too dark');
    print(`Baseline background ${background}`);

    const launcher = new Gio.SubprocessLauncher({flags: Gio.SubprocessFlags.NONE});
    launcher.setenv('WAYLAND_DISPLAY', 'gnome-shell-test-display', true);
    const fixture = launcher.spawnv([
        GLib.getenv('DEADLOCKED_TEST_BINARY'), '--ignored', '--exact', '--nocapture',
        'ui::window_context::tests::gnome_overlay_alpha_fixture',
    ]);
    try {
        let overlay;
        await waitFor(() => {
            overlay = global.get_window_actors().map(actor => actor.meta_window)
                .find(window => window.get_wm_class() === 'org.deadlocked.Overlay');
            return overlay && matchingGeometry(game, overlay);
        }, 'overlay did not cover the fullscreen game');
        await Scripting.sleep(300);
        const marker = await colorAt(80, 80);
        check(marker[2] > 0.8 && marker[0] < 0.2 && marker[1] < 0.2,
            `overlay marker is not visible ${marker}`);
        const composited = await colorAt(600, 400);
        print(`Composited background ${composited}`);
        check(composited.every((channel, index) => Math.abs(channel - background[index]) < 0.03),
            `transparent overlay obscured the game ${composited} instead of ${background}`);
        check(global.display.focus_window === game, 'overlay stole keyboard focus');
        check(!overlay.is_fullscreen(), 'transparent overlay entered fullscreen');

        game.unmake_fullscreen();
        game.move_resize_frame(true, 180, 130, 800, 450);
        await waitFor(() => {
            const rect = game.get_frame_rect();
            return rect.width === 800 && rect.height === 450
                && matchingGeometry(game, overlay) && !game.is_fullscreen();
        },
            'overlay failed to follow the windowed game');
        game.make_fullscreen();
        await waitFor(() => game.get_client_content_rect().height === 720 && matchingGeometry(game, overlay),
            'overlay failed to follow the game back to fullscreen');
        await Scripting.sleep(200);
        const restored = await colorAt(600, 400);
        check(restored.every((channel, index) => Math.abs(channel - background[index]) < 0.03),
            'game background became opaque after returning to fullscreen');
        Main.overview.show();
        await waitFor(() => !overlay.get_compositor_private().visible, 'overlay leaked into overview');
        Main.overview.hide();
        game.activate(global.get_current_time());
        await waitFor(() => overlay.get_compositor_private().visible, 'overlay failed to return from overview');
        game.minimize();
        await waitFor(() => !overlay.get_compositor_private().visible, 'overlay leaked over minimized game');
        print('GNOME OVERLAY PIXEL COMPOSITING TEST PASSED');
    } finally {
        fixture.send_signal(15);
        await fixture.wait_async(null);
        await Scripting.destroyTestWindows();
    }
}
