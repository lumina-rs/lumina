use super::*;

#[test]
fn identical_images_match() {
    let golden = GoldenTest::new("/tmp/test_golden");
    let pixels = vec![128u8; 4 * 4 * 4]; // 4x4 gray image

    let result = golden.compare_pixels(&pixels, &pixels, 4, 4);

    assert!(result.matches);
    assert_eq!(result.mean_error, 0.0);
    assert_eq!(result.max_error, 0);
    assert_eq!(result.differing_pixels, 0);
}

#[test]
fn diff_budget_absorbs_scattered_pixels() {
    // 1 differing pixel out of 16 = 6.25%; a 10% budget matches, the
    // default zero budget does not.
    let expected = vec![100u8; 4 * 4 * 4];
    let mut actual = expected.clone();
    actual[0] = 200;

    let strict = GoldenTest::new("/tmp/test_golden");
    assert!(!strict.compare_pixels(&expected, &actual, 4, 4).matches);

    let budgeted = GoldenTest::new("/tmp/test_golden").with_max_diff_fraction(0.10);
    let result = budgeted.compare_pixels(&expected, &actual, 4, 4);
    assert!(result.matches);
    // The result still reports the truth about the difference.
    assert_eq!(result.differing_pixels, 1);
}

#[test]
fn diff_budget_does_not_hide_real_regressions() {
    // A quarter of the image changed — far beyond any rasterizer noise.
    let expected = vec![100u8; 4 * 4 * 4];
    let mut actual = expected.clone();
    for p in 0..4 {
        actual[p * 4] = 200;
    }
    let budgeted = GoldenTest::new("/tmp/test_golden").with_max_diff_fraction(0.10);
    assert!(!budgeted.compare_pixels(&expected, &actual, 4, 4).matches);
}

#[test]
fn small_differences_within_tolerance() {
    let golden = GoldenTest::new("/tmp/test_golden").with_tolerance(5);

    let expected = vec![100u8; 4 * 4 * 4];
    let mut actual = expected.clone();
    actual[0] = 103; // Diff of 3, within tolerance

    let result = golden.compare_pixels(&expected, &actual, 4, 4);

    assert!(result.matches);
    assert_eq!(result.differing_pixels, 0);
}

#[test]
fn large_differences_detected() {
    let golden = GoldenTest::new("/tmp/test_golden").with_tolerance(2);

    let expected = vec![100u8; 4 * 4 * 4];
    let mut actual = expected.clone();
    actual[0] = 150; // Diff of 50, exceeds tolerance

    let result = golden.compare_pixels(&expected, &actual, 4, 4);

    assert!(!result.matches);
    assert_eq!(result.differing_pixels, 1);
    assert_eq!(result.max_error, 50);
}

fn info(name: &str, backend: wgpu::Backend) -> wgpu::AdapterInfo {
    wgpu::AdapterInfo {
        name: name.to_owned(),
        vendor: 0,
        device: 0,
        device_type: wgpu::DeviceType::DiscreteGpu,
        device_pci_bus_id: String::new(),
        driver: "drv".to_owned(),
        driver_info: "1.0".to_owned(),
        backend,
        subgroup_min_size: 0,
        subgroup_max_size: 0,
        transient_saves_memory: Some(false),
        limit_bucket: None,
    }
}

/// A fresh, empty golden root for one test.
fn scratch_root(test: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("lumina-golden-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch root");
    root
}

fn gray(level: u8) -> Vec<u8> {
    vec![level; 4 * 4 * 4]
}

#[test]
fn provenance_round_trips_through_toml_with_escapes() {
    let record = BaselineProvenance {
        adapter: r#"Odd "GPU" \ name"#.to_owned(),
        backend: "Vulkan".to_owned(),
        driver: "radv".to_owned(),
        driver_info: "Mesa 26.2.2".to_owned(),
    };
    let root = scratch_root("provenance_roundtrip");
    record.save(&root).expect("save");
    let text = std::fs::read_to_string(BaselineProvenance::path(&root)).expect("read");
    assert!(
        text.lines().take(2).all(|l| l.starts_with('#')),
        "record carries its explanation:\n{text}"
    );
    assert_eq!(BaselineProvenance::load(&root).expect("load"), Some(record));
}

#[test]
fn missing_provenance_reads_as_none_and_garbage_is_an_error() {
    let root = scratch_root("provenance_missing");
    assert_eq!(BaselineProvenance::load(&root).expect("load"), None);
    std::fs::write(BaselineProvenance::path(&root), "adapter = unquoted\n").expect("write");
    assert!(matches!(
        BaselineProvenance::load(&root),
        Err(GoldenTestError::InvalidProvenance(_))
    ));
}

#[test]
fn same_gpu_ignores_driver_version() {
    let a = BaselineProvenance::of(&info("GPU", wgpu::Backend::Vulkan));
    let mut b = a.clone();
    b.driver_info = "2.0".to_owned();
    assert!(a.same_gpu(&b));
    b.backend = "Gl".to_owned();
    assert!(!a.same_gpu(&b));
}

#[test]
fn update_writes_the_baseline_and_its_provenance() {
    let root = scratch_root("update_writes_record");
    let golden = GoldenTest::new(&root)
        .with_create_if_missing(true)
        .with_subdir("shapes")
        .with_adapter(&info("GPU A", wgpu::Backend::Vulkan));
    let result = golden.compare("box", &gray(100), 4, 4).expect("compare");
    assert!(result.matches);
    assert!(
        root.join("shapes/box.png").exists(),
        "golden lands under the subdir"
    );
    assert_eq!(
        BaselineProvenance::load(&root).expect("load"),
        Some(BaselineProvenance::of(&info(
            "GPU A",
            wgpu::Backend::Vulkan
        ))),
        "record lands at the root"
    );
}

#[test]
fn another_gpu_is_refused_before_pixels_are_compared() {
    let root = scratch_root("refuse_other_gpu");
    GoldenTest::new(&root)
        .with_create_if_missing(true)
        .with_adapter(&info("GPU A", wgpu::Backend::Vulkan))
        .compare("box", &gray(100), 4, 4)
        .expect("write");

    // Identical pixels, different GPU: still refused in strict mode.
    let other = GoldenTest::new(&root).with_adapter(&info("GPU B", wgpu::Backend::Metal));
    match other.compare("box", &gray(100), 4, 4) {
        Err(GoldenTestError::AdapterMismatch(m)) => {
            assert_eq!(m.baseline.adapter, "GPU A");
            assert_eq!(m.current.adapter, "GPU B");
            // What an `expect` on the comparison prints: the guidance.
            let shown = format!("{m:?}");
            assert!(shown.contains("LUMINA_ADAPTER=\"GPU A\""), "{shown}");
            assert!(shown.contains("GOLDEN_MAX_DIFF_PERCENT"), "{shown}");
        }
        other => panic!("expected AdapterMismatch, got {other:?}"),
    }
    assert!(
        !root.join("box_actual.png").exists(),
        "no pixel comparison ran"
    );

    // The same GPU, and an unpinned run, compare normally.
    let same = GoldenTest::new(&root).with_adapter(&info("GPU A", wgpu::Backend::Vulkan));
    assert!(
        same.compare("box", &gray(100), 4, 4)
            .expect("compare")
            .matches
    );
    assert!(
        GoldenTest::new(&root)
            .compare("box", &gray(100), 4, 4)
            .expect("compare")
            .matches
    );
}

#[test]
fn cross_rasterizer_mode_compares_another_gpu_within_its_budget() {
    let root = scratch_root("cross_rasterizer_budget");
    GoldenTest::new(&root)
        .with_create_if_missing(true)
        .with_adapter(&info("GPU A", wgpu::Backend::Vulkan))
        .compare("box", &gray(100), 4, 4)
        .expect("write");
    let mut drifted = gray(100);
    drifted[0] = 110; // one pixel of 16 = 6.25%

    let budgeted = GoldenTest::new(&root)
        .with_adapter(&info("GPU B", wgpu::Backend::Metal))
        .with_max_diff_fraction(0.10);
    assert!(
        budgeted
            .compare("box", &drifted, 4, 4)
            .expect("compare")
            .matches
    );

    let tight = GoldenTest::new(&root)
        .with_adapter(&info("GPU B", wgpu::Backend::Metal))
        .with_max_diff_fraction(0.01);
    assert!(
        !tight
            .compare("box", &drifted, 4, 4)
            .expect("compare")
            .matches
    );
}

#[test]
fn mean_error_budget_applies_only_in_cross_rasterizer_mode() {
    // Every pixel one level off: 100% over the pixel budget, mean 1.0.
    let expected = gray(100);
    let grain = gray(103);
    let strict = GoldenTest::new("/tmp/unused").with_mean_error_budget(GoldenTest::BLUR_MEAN_ERROR);
    assert!(!strict.compare_pixels(&expected, &grain, 4, 4).matches);

    let cross = strict.clone().with_max_diff_fraction(0.01);
    assert!(cross.compare_pixels(&expected, &grain, 4, 4).matches);

    // A defect: a quarter of the image off by 40 levels, mean 10.
    let mut defect = gray(100);
    for p in 0..4 {
        for c in 0..4 {
            defect[p * 4 + c] = 140;
        }
    }
    assert!(!cross.compare_pixels(&expected, &defect, 4, 4).matches);
}

#[test]
fn diff_percentage_calculation() {
    let result = ComparisonResult {
        matches: false,
        mean_error: 5.0,
        max_error: 50,
        differing_pixels: 25,
        total_pixels: 100,
    };

    assert!((result.diff_percentage() - 25.0).abs() < 0.001);
}

#[test]
fn ssim_identical_uniform() {
    // 16×16 uniform gray — SSIM of identical images must be 1.0
    let pixels = vec![128u8; 16 * 16 * 4];
    let score = compute_ssim(&pixels, &pixels, 16, 16);
    assert!(
        (score - 1.0).abs() < 1e-10,
        "identical images should have SSIM ≈ 1.0, got {score}"
    );
}

#[test]
fn ssim_identical_patterned() {
    // 16×16 with varying pixel values — confirms non-trivial variance case
    let mut pixels = vec![0u8; 16 * 16 * 4];
    for i in 0..(16 * 16) {
        let v = ((i * 17) % 256) as u8;
        pixels[i * 4] = v;
        pixels[i * 4 + 1] = v / 2;
        pixels[i * 4 + 2] = 255 - v;
        pixels[i * 4 + 3] = 255;
    }
    let score = compute_ssim(&pixels, &pixels, 16, 16);
    assert!(
        (score - 1.0).abs() < 1e-10,
        "identical patterned images should have SSIM ≈ 1.0, got {score}"
    );
}

#[test]
fn ssim_completely_different() {
    // Uniform black vs uniform white — should be near zero
    let black = vec![0u8; 16 * 16 * 4];
    let white = vec![255u8; 16 * 16 * 4];
    let score = compute_ssim(&black, &white, 16, 16);
    assert!(
        score < 0.01,
        "black vs white should have very low SSIM, got {score}"
    );
}

#[test]
fn ssim_slight_perturbation() {
    // Small noise should yield SSIM close to 1.0
    let mut base = vec![0u8; 32 * 32 * 4];
    for i in 0..(32 * 32) {
        let v = ((i * 7 + 50) % 200) as u8;
        base[i * 4] = v;
        base[i * 4 + 1] = v;
        base[i * 4 + 2] = v;
        base[i * 4 + 3] = 255;
    }
    let mut noisy = base.clone();
    // Perturb every 5th pixel by ±2
    for i in (0..32 * 32).step_by(5) {
        noisy[i * 4] = noisy[i * 4].saturating_add(2);
        noisy[i * 4 + 1] = noisy[i * 4 + 1].saturating_sub(1);
    }
    let score = compute_ssim(&base, &noisy, 32, 32);
    assert!(
        score > 0.98,
        "slightly perturbed images should have SSIM > 0.98, got {score}"
    );
}

#[test]
fn ssim_moderate_noise() {
    // Moderate noise — SSIM should be clearly below 1 but above 0
    let mut base = vec![128u8; 32 * 32 * 4];
    for i in 0..(32 * 32) {
        base[i * 4 + 3] = 255;
    }
    let mut noisy = base.clone();
    for i in 0..(32 * 32) {
        let offset = ((i * 37) % 60) as u8;
        noisy[i * 4] = noisy[i * 4].wrapping_add(offset);
    }
    let score = compute_ssim(&base, &noisy, 32, 32);
    assert!(
        score > 0.3 && score < 0.99,
        "moderate noise should yield intermediate SSIM, got {score}"
    );
}

/// Only an explicit opt-in rewrites baselines. `0`, an empty value, or a
/// stale `export UPDATE_GOLDEN=` must compare — silently overwriting every
/// baseline looks exactly like a run where nothing regressed.
#[test]
fn update_is_requested_only_by_an_explicit_opt_in() {
    assert!(update_requested_from(Some("1")));
    assert!(update_requested_from(Some("true")));
    assert!(update_requested_from(Some("TRUE")));
    assert!(update_requested_from(Some(" 1 ")));

    assert!(!update_requested_from(None));
    assert!(!update_requested_from(Some("")));
    assert!(!update_requested_from(Some("0")));
    assert!(!update_requested_from(Some("false")));
    assert!(!update_requested_from(Some("yes")));
}

/// A golden root holding a `box` baseline of `gray(100)` rendered on GPU A,
/// and the tester for it on the same GPU.
fn baseline_on_gpu_a(test: &str) -> (PathBuf, GoldenTest) {
    let root = scratch_root(test);
    let golden = GoldenTest::new(&root).with_adapter(&info("GPU A", wgpu::Backend::Vulkan));
    golden
        .clone()
        .with_create_if_missing(true)
        .compare("box", &gray(100), 4, 4)
        .expect("write");
    (root, golden)
}

/// Whether the rendered and difference images of a failed `box` comparison are on disk.
fn failure_images(root: &Path) -> [bool; 2] {
    ["box_actual.png", "box_diff.png"].map(|name| root.join(name).exists())
}

#[test]
fn a_passing_comparison_removes_what_an_earlier_failure_left() {
    let (root, golden) = baseline_on_gpu_a("failure_images_pass");
    assert!(
        !golden
            .compare("box", &gray(150), 4, 4)
            .expect("compare")
            .matches
    );
    assert_eq!(failure_images(&root), [true, true], "a failure leaves both");

    assert!(
        golden
            .compare("box", &gray(100), 4, 4)
            .expect("compare")
            .matches
    );
    assert_eq!(failure_images(&root), [false, false]);
}

#[test]
fn a_failing_comparison_replaces_the_earlier_failure_images() {
    let (root, golden) = baseline_on_gpu_a("failure_images_replaced");
    golden.compare("box", &gray(150), 4, 4).expect("compare");
    golden.compare("box", &gray(200), 4, 4).expect("compare");
    let rendered = image::open(root.join("box_actual.png"))
        .expect("rendered")
        .to_rgba8();
    assert_eq!(
        rendered.as_raw(),
        &gray(200),
        "the images show the latest render"
    );
}

#[test]
fn a_size_mismatch_removes_the_earlier_failure_images() {
    let (root, golden) = baseline_on_gpu_a("failure_images_size");
    golden.compare("box", &gray(150), 4, 4).expect("compare");
    assert!(matches!(
        golden.compare("box", &[100u8; 2 * 2 * 4], 2, 2),
        Err(GoldenTestError::DimensionMismatch { .. })
    ));
    assert_eq!(failure_images(&root), [false, false]);
}

#[test]
fn rewriting_the_golden_removes_the_earlier_failure_images() {
    let (root, golden) = baseline_on_gpu_a("failure_images_rewrite");
    golden.compare("box", &gray(150), 4, 4).expect("compare");
    golden
        .clone()
        .with_create_if_missing(true)
        .compare("box", &gray(150), 4, 4)
        .expect("rewrite");
    assert_eq!(failure_images(&root), [false, false], "UPDATE_GOLDEN");

    golden.compare("box", &gray(200), 4, 4).expect("compare");
    golden
        .update_golden("box", &gray(200), 4, 4)
        .expect("update");
    assert_eq!(failure_images(&root), [false, false], "update_golden");
}

#[test]
fn a_comparison_refused_for_another_gpu_keeps_the_earlier_failure_images() {
    let (root, golden) = baseline_on_gpu_a("failure_images_other_gpu");
    golden.compare("box", &gray(150), 4, 4).expect("compare");
    let other = GoldenTest::new(&root).with_adapter(&info("GPU B", wgpu::Backend::Metal));
    assert!(matches!(
        other.compare("box", &gray(100), 4, 4),
        Err(GoldenTestError::AdapterMismatch(_))
    ));
    assert_eq!(failure_images(&root), [true, true]);
}
