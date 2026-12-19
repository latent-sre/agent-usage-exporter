//! Shared wire rules for the native receiver and independent export queues.
use opentelemetry_proto::tonic::metrics::v1::metric::Data;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Transport {
    Http,
    Grpc,
}

impl Transport {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Grpc => "grpc",
        }
    }
}

pub(crate) const PROTOBUF: &str = "application/x-protobuf";

// RFC 9110 §8.3.1. Match the whole media type independently of casing and
// parameters. The body still has to decode as the expected protobuf message.
pub(crate) fn is_protobuf(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim_ascii().eq_ignore_ascii_case(PROTOBUF))
}

// One histogram is one point, regardless of the number of buckets.
pub(crate) fn point_count(data: Option<&Data>) -> usize {
    match data {
        Some(Data::Sum(s)) => s.data_points.len(),
        Some(Data::Gauge(g)) => g.data_points.len(),
        Some(Data::Histogram(h)) => h.data_points.len(),
        Some(Data::ExponentialHistogram(h)) => h.data_points.len(),
        Some(Data::Summary(s)) => s.data_points.len(),
        None => 0,
    }
}
