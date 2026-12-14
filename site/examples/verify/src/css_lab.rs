//! Documentation example: a document-local Lab(D50) CSS color function.
use rwg::css::{
    CssEvalContext, CssEvaluator, CssExpectedType, CssExpr, CssFunction,
    CssFunctionCall, CssFunctionError,
};
use rwg::{Color, Value};

pub struct Lab;

impl CssFunction for Lab {
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        evaluator: &mut CssEvaluator<'_>,
        expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        if !matches!(expected, CssExpectedType::Color | CssExpectedType::Any) {
            return Err(CssFunctionError::new("lab() returns a color"));
        }
        if !call.named.is_empty() {
            return Err(CssFunctionError::new("lab() has no named arguments"));
        }
        // Standard whitespace-separated opaque form; commas are rejected.
        let [CssExpr::List(args)] = call.positional.as_slice() else {
            return Err(CssFunctionError::new("use lab(L a b)"));
        };
        if args.len() != 3 {
            return Err(CssFunctionError::new("lab() requires three channels"));
        }
        let channel = |index: usize,
                       percentage_scale: f64,
                       evaluator: &mut CssEvaluator<'_>|
         -> Result<f64, CssFunctionError> {
            let value = evaluator.evaluate(
                &args[index],
                CssExpectedType::Any,
                context,
            )?;
            let number = match value {
                Value::Int(n) => n as f64,
                Value::Int64(n) => n as f64,
                Value::Float(n) => n,
                Value::Length(n) if n.unit == rwg_value::LengthUnit::Percent => {
                    n.value as f64 * percentage_scale
                }
                _ => {
                    return Err(CssFunctionError::new(
                        "expected a number or percentage",
                    ));
                }
            };
            if !number.is_finite() {
                return Err(CssFunctionError::new(
                    "lab() channels must be finite",
                ));
            }
            Ok(number)
        };
        let l = channel(0, 1.0, evaluator)?.clamp(0.0, 100.0);
        let a = channel(1, 1.25, evaluator)?;
        let b = channel(2, 1.25, evaluator)?;
        Ok(Value::Color(lab_to_srgb(l, a, b)))
    }
}

pub fn lab_to_srgb(l: f64, a: f64, b: f64) -> Color {
    let fy = (l + 16.0) / 116.0;
    let inverse = |t: f64| {
        if t > 6.0 / 29.0 {
            t * t * t
        } else {
            (116.0 * t - 16.0) / (24389.0 / 27.0)
        }
    };
    // Lab -> XYZ, relative to the D50 reference white.
    let xyz_d50 = [
        inverse(fy + a / 500.0) * (0.3457 / 0.3585),
        inverse(fy),
        inverse(fy - b / 200.0) * ((1.0 - 0.3457 - 0.3585) / 0.3585),
    ];
    // Bradford adaptation: D50 -> D65 (sRGB's white point).
    let xyz_d65 = multiply(
        [
            [0.9554734215, -0.0230984549, 0.0632592432],
            [-0.0283697093, 1.0099953981, 0.0210414412],
            [0.0123140149, -0.0205076493, 1.3303659262],
        ],
        xyz_d50,
    );
    let linear = multiply(
        [
            [3.2409699419, -1.5373831776, -0.4986107603],
            [-0.9692436363, 1.8759675015, 0.0415550574],
            [0.0556300797, -0.2039769589, 1.0569715142],
        ],
        xyz_d65,
    );
    let encode = |v: f64| -> u8 {
        // Simple channel clipping, not perceptual gamut mapping.
        let v = v.clamp(0.0, 1.0);
        let encoded = if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0).round() as u8
    };
    Color::rgb(encode(linear[0]), encode(linear[1]), encode(linear[2]))
}

fn multiply(matrix: [[f64; 3]; 3], vector: [f64; 3]) -> [f64; 3] {
    matrix
        .map(|row| row[0] * vector[0] + row[1] * vector[1] + row[2] * vector[2])
}
