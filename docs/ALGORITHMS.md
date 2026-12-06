# Mathematical & Computer Vision Algorithms (`ALGORITHMS.md`)

Every algorithm implemented across `ar-math`, `ar-camera`, `ar-vision`, `ar-slam`, `ar-sfm`, `ar-mvs`, `ar-gaussian-splat`, `ar-mesh`, and `ar-qrcode` is specified below with formulation, complexity, stability analysis, failure modes, and verification strategy.

---

## 1. Linear Algebra, Lie Groups & Numerical Optimization (`ar-math`)

### 1.1 SE(3) & SO(3) Rigid Transformations
- **Formulation**:
  - Rotation $R \in SO(3)$ stored as unit quaternion $q = (w, x, y, z) \in \mathbb{S}^3$ or $3\times 3$ orthogonal matrix ($R^T R = I, \det R = 1$).
  - Exponential map $\exp(\hat{\omega})$ (Rodrigues' formula) maps $\omega \in \mathbb{R}^3$ ($\theta = \|\omega\|_2$) to $SO(3)$:
    $$R = I + \frac{\sin\theta}{\theta}[\omega]_\times + \frac{1-\cos\theta}{\theta^2}[\omega]_\times^2$$
    with Taylor expansion $1 - \theta^2/6$ and $1/2 - \theta^2/24$ for $\theta < 10^{-6}$ to avoid division by zero.
  - Pose $T \in SE(3)$: $T = \begin{bmatrix} R & t \\ 0 & 1 \end{bmatrix}$, inverse $T^{-1} = \begin{bmatrix} R^T & -R^T t \\ 0 & 1 \end{bmatrix}$.
- **Complexity**: $O(1)$ time & space.
- **Numerical Stability**: Re-normalize quaternions after composition; enforce $\det(U V^T) = +1$ via SVD projection when converting noisy matrices back to $SO(3)$.
- **Tests**: Identity, $T \cdot T^{-1} = I$, $\det(R)=1$, Rodrigues small-angle limit.

### 1.2 Singular Value Decomposition & Eigen Decomposition
- **Formulation**: Thin/full SVD $A = U \Sigma V^T$ ($A \in \mathbb{R}^{m\times n}$) and symmetric Jacobi/QR eigendecomposition $S = Q \Lambda Q^T$ via `nalgebra`.
- **AR Purpose**: Essential/Fundamental matrix enforcement (zeroing smallest singular value / averaging top two), DLT homography/PnP nullspace extraction, PCA normal estimation, and 3D Gaussian covariance axes.
- **Complexity**: $O(\min(mn^2, m^2 n))$ time, $O(mn)$ space.
- **Failure Cases**: Rank-deficient or collinear point configurations produce near-zero singular value gaps (mitigated by condition-number checks $\sigma_1 / \sigma_{n-1}$ and Hartley isotropic normalization).

### 1.3 Nonlinear Least Squares: Gauss-Newton & Levenberg-Marquardt (LM)
- **Formulation**: Minimize $E(x) = \frac{1}{2} \sum_i \|r_i(x)\|_2^2$ with Jacobian $J = \frac{\partial r}{\partial x}$.
  $$(J^T W J + \lambda \operatorname{diag}(J^T W J)) \Delta x = -J^T W r$$
  where Huber/Cauchy robust loss weights $W$ downweight outliers. Damping $\lambda$ shrinks on step acceptance and grows on rejection.
- **AR Purpose**: Camera pose refinement (PnP), Bundle Adjustment, EKF/pose-graph optimization.
- **Complexity**: Per iteration $O(m p^2 + p^3)$ dense or $O(N_{\text{cam}}^3)$ via Schur complement in Bundle Adjustment.
- **Stability**: Always clamp $\lambda \in [10^{-10}, 10^{10}]$; use Cholesky (`LL^T`) with fallback to damped SVD/QR if normal matrix is ill-conditioned.

### 1.4 Adam Optimizer & Numerical Differentiation
- **Formulation**:
  $$m_t = \beta_1 m_{t-1} + (1-\beta_1) g_t, \quad v_t = \beta_2 v_{t-1} + (1-\beta_2) g_t^2$$
  $$\hat{m}_t = \frac{m_t}{1-\beta_1^t}, \quad \hat{v}_t = \frac{v_t}{1-\beta_2^t}, \quad \theta_t = \theta_{t-1} - \alpha \frac{\hat{m}_t}{\sqrt{\hat{v}_t} + \epsilon}$$
- **Numerical Differentiation Verification**: Central finite difference $\frac{f(x + h e_i) - f(x - h e_i)}{2h}$ ($h = 10^{-5}$) verifies analytical Jacobians and 3DGS gradients.

---

## 2. Camera Geometry & Calibration (`ar-camera`)

### 2.1 Pinhole Projection & Brown-Conrady Lens Distortion
- **Formulation**: Point $X_c = (X, Y, Z)^T$ in camera frame projects to normalized coordinates $(x, y) = (X/Z, Y/Z)$, $r^2 = x^2 + y^2$:
  $$x_d = x(1 + k_1 r^2 + k_2 r^4 + k_3 r^6) + 2 p_1 x y + p_2 (r^2 + 2 x^2)$$
  $$y_d = y(1 + k_1 r^2 + k_2 r^4 + k_3 r^6) + p_1 (r^2 + 2 y^2) + 2 p_2 x y$$
  $$u = f_x x_d + c_x, \quad v = f_y y_d + c_y$$
- **Undistortion**: 5–10 Newton-Raphson iterations invert $(x_d, y_d) \mapsto (x, y)$.
- **Failure Cases**: $Z \le 0$ (behind camera), extreme wide-angle polynomial divergence outside calibrated FoV.

### 2.2 Zhang Planar Calibration / DLT Homography
- **Formulation**: Estimates homographies $H_k$ across planar calibration views; solves linear constraints on $B = K^{-T} K^{-1}$ ($V b = 0$), extracts $K$ via Cholesky, then refines $(K, k_1, k_2, p_1, p_2, \{R_k, t_k\})$ with LM minimizing reprojection error.
- **Complexity**: $O(N_{\text{views}} \cdot N_{\text{pts}})$ per LM iteration.

---

## 3. Computer Vision Engine (`ar-vision`)

### 3.1 Gaussian Filtering & Canny Edge Detection
- **Gaussian**: Separable 1D kernel $G_\sigma(x) = \frac{1}{\sqrt{2\pi}\sigma} e^{-x^2/(2\sigma^2)}$ applied horizontally then vertically. Complexity: $O(W H k)$ time (vs $O(W H k^2)$ 2D), $O(W H)$ space.
- **Canny**: Gaussian smooth -> Sobel $(G_x, G_y)$ magnitude & quantized 4-bin direction -> non-maximum suppression -> double-threshold hysteresis BFS. Complexity: $O(WH)$. Failure case: low-contrast scenes if fixed thresholds used (mitigated via adaptive Otsu/median-based thresholds).

### 3.2 Feature Detection & Description: FAST, BRIEF, ORB, SIFT
- **FAST-9**: Checks 16-pixel Bresenham circle around pixel $p$: corner if $\ge 9$ contiguous pixels exceed $I_p + t$ or fall below $I_p - t$, followed by Harris/Shi-Tomasi corner score NMS. Time: $O(WH)$. Failure: high noise or blur.
- **ORB (Oriented FAST + Rotated BRIEF)**: Multi-scale image pyramid (factor $1.2$), intensity-centroid orientation $\theta = \operatorname{atan2}(m_{01}, m_{10})$, 256-bit binary descriptor comparing Gaussian-smoothed pixel pairs rotated by $\theta$. Hamming distance via hardware `POPCNT` (`u64::count_ones()`).
- **SIFT-style DoG**: Difference-of-Gaussians pyramid $D(x, y, \sigma) = L(x, y, k\sigma) - L(x, y, \sigma)$, 26-neighbor extremum + Hessian edge-ratio rejection, 36-bin gradient orientation assignment, $4\times 4 \times 8 = 128$-D L2-normalized descriptor. Complexity: $O(WH \cdot \text{octaves} \cdot \text{scales})$.

### 3.3 Matching, Lowe's Ratio Test & RANSAC
- **Matching**: Hamming distance (`popcnt`) for ORB (`u64` x 4) or squared L2 for SIFT. **Lowe's Ratio Test**: accept match iff $d_1 < \rho \, d_2$ ($\rho \in [0.70, 0.80]$). Complexity: $O(N_1 N_2)$ brute-force (Rayon parallelized) or $O(N_1 \log N_2)$ LSH/VP-tree.
- **RANSAC**: Adaptive iteration count $N = \frac{\log(1-p)}{\log(1 - w^s)}$ ($p=0.99$, sample size $s$, dynamic inlier ratio $w$). Applied to Homography ($s=4$, DLT), Fundamental Matrix ($s=8$, normalized 8-point + Sampson distance), Essential Matrix ($s=5$ or normalized 8-point + SVD rank-2 enforcement), and PnP ($s=4$ EPnP/P3P + LM refinement).
- **Failure Cases**: Planar scenes cause Fundamental Matrix degeneracy (solved via model selection GRIC / Homography vs F ratio); pure camera rotation causes zero baseline (detect via median parallax angle $< 1^\circ$).

### 3.4 Pyramidal Lucas-Kanade Optical Flow
- **Formulation**: Solves aperture-problem structure tensor $\begin{bmatrix} \sum I_x^2 & \sum I_x I_y \\ \sum I_x I_y & \sum I_y^2 \end{bmatrix} \begin{bmatrix} u \\ v \end{bmatrix} = -\begin{bmatrix} \sum I_x I_t \\ \sum I_y I_t \end{bmatrix}$ coarse-to-fine across Gaussian pyramid levels with iterative window warping.
- **Complexity**: $O(N_{\text{pts}} \cdot W_{\text{patch}}^2 \cdot L_{\text{levels}} \cdot I_{\text{iter}})$.
- **Failure Cases**: Large motion exceeding pyramid top level, illumination jumps, aperture ambiguity along edges (rejected via minimum eigenvalue $\lambda_{\min}$ check).

---

## 4. Visual SLAM (`ar-slam`) & Photogrammetry (`ar-sfm`, `ar-mvs`)

### 4.1 Experimental Monocular Visual SLAM
- **Pipeline**: Frame -> Undistort -> ORB extract + LK optical flow tracking -> Dual Homography/Fundamental two-view initialization -> Keyframe selection (parallax & tracked-ratio criteria) -> Local map triangulation -> Local Bundle Adjustment -> Loop closure (binary descriptor BoW/LSH + Sim(3)/RANSAC verification) -> Pose Graph Optimization -> EKF smoothing.
- **Critical Scale Limitation**: Monocular SLAM recovers translation only **up to an unknown global scale factor** $s > 0$. Metric measurements require known baseline, depth sensor, or WebXR/ARCore/ARKit integration.

### 4.2 Structure from Motion & Multi-View Stereo
- **SfM**: Image quality gating (Laplacian blur $\operatorname{Var}(\nabla^2 I)$, exposure histograms) -> pair matching -> geometric verification -> best initial pair (high inliers + $> 4^\circ$ median parallax) -> incremental PnP + multi-view DLT triangulation + global LM Bundle Adjustment.
- **MVS**: PatchMatch depth/normal propagation using Zero-Mean Normalized Cross-Correlation (ZNCC) photometric consistency -> multi-view geometric depth consistency filtering -> statistical outlier removal -> voxel TSDF / Screened Poisson signed-distance fusion -> Marching Cubes surface extraction.
- **Degeneracy Detection**: Explicit structured errors for insufficient overlap ($< 15$ verified matches), blurry frames, pure rotation (baseline ratio $< 0.01$), or low lighting contrast.

---

## 5. 3D Gaussian Splatting (`ar-gaussian-splat`)

- **Primitive Representation**: Position $\mu \in \mathbb{R}^3$, scale $s = \exp(\tilde{s}) \in \mathbb{R}_+^3$, rotation quaternion $q \in \mathbb{S}^3$, logit opacity $\alpha = \sigma(\tilde{\alpha}) \in (0, 1)$, spherical harmonics coefficients $c \in \mathbb{R}^{(L+1)^2 \times 3}$ (degree $L \le 3$).
- **3D Covariance & 2D EWA Projection** (Zwicker / Kerbl et al. 2023):
  $$\Sigma = R S S^T R^T, \qquad \Sigma'_{2D} = (J W \Sigma W^T J^T)_{[0..2, 0..2]} + 0.3 I_2$$
  where $W$ is world-to-camera rotation and $J$ is the Jacobian of perspective projection at $t = W \mu + p$.
- **Tile-Based Alpha Compositing**: Sort visible splats front-to-back by camera depth $z_c$ (GPU radix sort / Rayon parallel radix sort); per $16\times 16$ tile accumulate transmittance $T_i = \prod_{j < i}(1 - \alpha_j G_j(x))$ and color $C(x) = \sum_i c_i \alpha_i G_i(x) T_i$.
- **Loss & Optimization**: $\mathcal{L} = (1 - \lambda)\mathcal{L}_1 + \lambda(1 - \operatorname{SSIM})$ ($\lambda = 0.2$) with analytical reverse-mode gradients through alpha compositing -> 2D covariance -> $(\mu, s, q, \tilde{\alpha}, c)$ updated by Adam.
- **Adaptive Density Control**: Every $N$ steps, clone small Gaussians with large positional gradient $\|\nabla_\mu \mathcal{L}\| > \tau_{\text{grad}}$, split large Gaussians (scale $> \tau_{\text{split}}$) into two scaled by $1/1.6$, and prune $\alpha < 0.005$ or oversized world splats.

---

## 6. Mesh Processing (`ar-mesh`) & QR Codes (`ar-qrcode`)

### 6.1 Quadric Error Metrics (QEM) Simplification (Garland & Heckbert 1997)
- Each triangle plane $a x + b y + c z + d = 0$ ($a^2+b^2+c^2=1$) defines fundamental quadric $K_p = p p^T \in \mathbb{R}^{4\times 4}$.
- Each vertex stores $Q_v = \sum_{f \ni v} K_{p_f}$. Collapsing edge $(v_1, v_2) \to \bar{v}$ solves $(Q_1 + Q_2)_{[0..3,0..3]} \bar{v}_{xyz} = -q$ (falling back to endpoint/midpoint if singular) with cost $\bar{v}^T (Q_1 + Q_2) \bar{v}$. Min-heap pops lowest-cost non-flipping edge collapse.
- Complexity: $O(E \log V)$ time, $O(V + E)$ space. Complemented by `meshopt` vertex cache & overdraw optimization.

### 6.2 QR Code Encoding & Verification
- ISO/IEC 18004 standard encoding via `qrcode` (EC levels L/M/Q/H; EC-H allows up to 30% recovery for center logo overlays) with ≥4-module quiet zones, exported to SVG/PNG and verified via `rqrr` round-trip decoding in automated tests.
